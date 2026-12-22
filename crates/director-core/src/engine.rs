//! The director: runs while you are live. Watches the screen and chat, decides when the host speaks,
//! asks Claude for the line, streams it to the avatar, and keeps the avatar session alive.

use crate::algorithm::{self, Action, DecisionInput, FeedState};
use crate::brain::{self, BrainRequest, ImageInput, PromptContext, SpeechCleaner, SKIP_TOKEN};
use crate::capture::{self, obs::Obs, Frame};
use crate::chat::{self, IncomingChat, Logger};
use crate::config::{FeedKind, LookTarget, Preset, Settings};
use crate::events::*;
use crate::memory::Memory;
use crate::mic;
use crate::names::NameGuard;
use crate::secrets::{self, SecretKey};
use crate::session::{ClockAction, SessionClock};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

/// Roughly how fast the avatar speaks, used to pace lines when there is no avatar (test mode)
/// and as a safety net if the overlay never reports that speech finished.
const WORDS_PER_SEC: f64 = 2.6;

#[derive(Debug)]
enum EngineCmd {
    Say(String),
    Quiet(bool),
    Overlay(OverlayEvent),
    SettingsChanged,
}

pub(crate) struct Inner {
    settings: RwLock<Settings>,
    settings_path: PathBuf,
    ui_tx: broadcast::Sender<UiEvent>,
    pub(crate) overlay_tx: broadcast::Sender<OverlayCommand>,
    pub(crate) overlay_clients: AtomicUsize,
    /// Co-host mic sound for the overlay (16 kHz mono 16-bit PCM chunks).
    pub(crate) mic_tx: broadcast::Sender<Arc<Vec<u8>>>,
    /// The host is talking right now (or just finished): used by the mic pause option.
    host_talking: AtomicBool,
    /// Settings › Pause the mic while the host is talking.
    mic_pause: AtomicBool,
    /// Some(mic) while an avatar session should be running.
    session_wanted: Mutex<Option<bool>>,
    cmd_tx: Mutex<Option<mpsc::UnboundedSender<EngineCmd>>>,
    run_task: Mutex<Option<JoinHandle<()>>>,
    pub(crate) http: reqwest::Client,
    status: Mutex<Status>,
}

#[derive(Clone)]
pub struct Director {
    pub(crate) inner: Arc<Inner>,
}

impl Director {
    pub fn new(settings_path: PathBuf) -> Self {
        let settings = Settings::load(&settings_path);
        // Make sure a fresh install has a settings file (and its overlay key) on disk.
        let _ = settings.save(&settings_path);
        let (ui_tx, _) = broadcast::channel(512);
        let (overlay_tx, _) = broadcast::channel(512);
        let (mic_tx, _) = broadcast::channel(64);
        let status = Status {
            preset: settings.preset().name,
            dry_run: settings.dry_run,
            ..Default::default()
        };
        Self {
            inner: Arc::new(Inner {
                settings: RwLock::new(settings),
                settings_path,
                ui_tx,
                overlay_tx,
                overlay_clients: AtomicUsize::new(0),
                mic_tx,
                host_talking: AtomicBool::new(false),
                mic_pause: AtomicBool::new(false),
                session_wanted: Mutex::new(None),
                cmd_tx: Mutex::new(None),
                run_task: Mutex::new(None),
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .build()
                    .expect("http client"),
                status: Mutex::new(status),
            }),
        }
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings.read().unwrap().clone()
    }

    pub fn save_settings(&self, mut s: Settings) -> anyhow::Result<()> {
        s.ensure_builtin_presets();
        s.save(&self.inner.settings_path)?;
        *self.inner.settings.write().unwrap() = s;
        self.send(EngineCmd::SettingsChanged);
        self.refresh_status(|st| {
            let s = self.settings();
            st.preset = s.preset().name;
            st.dry_run = s.dry_run;
        });
        Ok(())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<UiEvent> {
        self.inner.ui_tx.subscribe()
    }

    pub fn status(&self) -> Status {
        let mut st = self.inner.status.lock().unwrap().clone();
        st.overlay_connected = self.inner.overlay_clients.load(Ordering::Relaxed) > 0;
        st
    }

    pub fn log(&self, level: LogLevel, text: impl Into<String>) {
        self.inner.log(level, text.into());
    }

    pub fn is_running(&self) -> bool {
        self.inner
            .run_task
            .lock()
            .unwrap()
            .as_ref()
            .map(|t| !t.is_finished())
            .unwrap_or(false)
    }

    pub fn start(&self) -> anyhow::Result<()> {
        if self.is_running() {
            return Ok(());
        }
        if secrets::get(SecretKey::Anthropic).is_none() {
            anyhow::bail!("add your Claude (Anthropic) API key in Settings first");
        }
        let s = self.settings();
        if !s.dry_run && secrets::get(SecretKey::Anam).is_none() {
            anyhow::bail!("add your Anam API key in Settings, or turn on test mode");
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *self.inner.cmd_tx.lock().unwrap() = Some(tx);
        let inner = self.inner.clone();
        let task = tokio::spawn(async move {
            run(inner.clone(), rx).await;
            inner.set_session(None);
            inner.update_status(|st| {
                st.running = false;
                st.speaking = false;
                st.thinking = false;
            });
        });
        *self.inner.run_task.lock().unwrap() = Some(task);
        self.refresh_status(|st| st.running = true);
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(t) = self.inner.run_task.lock().unwrap().take() {
            t.abort();
        }
        *self.inner.cmd_tx.lock().unwrap() = None;
        self.inner.set_session(None);
        let _ = self.inner.overlay_tx.send(OverlayCommand::Interrupt);
        self.refresh_status(|st| {
            st.running = false;
            st.speaking = false;
            st.thinking = false;
            st.avatar_live = false;
        });
        self.log(LogLevel::Info, "Director stopped");
    }

    /// Microphones co-host mode can use.
    pub fn list_mics(&self) -> anyhow::Result<Vec<mic::MicInfo>> {
        mic::list()
    }

    /// Records a microphone for a few seconds and sends its level to the control panel (the
    /// Settings test button). Returns the mic actually used and the loudest level heard (0..1).
    pub async fn test_mic(&self, device: String) -> anyhow::Result<(String, f32)> {
        let (tx, mut rx) = mpsc::channel(64);
        let capture = tokio::task::spawn_blocking(move || mic::start(&device, tx)).await??;
        let name = capture.device.clone();
        let end = tokio::time::Instant::now() + Duration::from_secs(4);
        let (mut peak, mut window) = (0f32, 0f32);
        let mut last = Instant::now();
        let emit = |level: f32, device: &str| {
            self.inner.emit(UiEvent::MicLevel {
                level,
                paused: false,
                device: device.to_string(),
                test: true,
            })
        };
        let result = loop {
            match tokio::time::timeout_at(end, rx.recv()).await {
                Ok(Some(mic::MicMsg::Chunk(c))) => {
                    let l = mic::level(&c);
                    peak = peak.max(l);
                    window = window.max(l);
                    if last.elapsed() >= Duration::from_millis(120) {
                        emit(window, &name);
                        window = 0.0;
                        last = Instant::now();
                    }
                }
                Ok(Some(mic::MicMsg::Error(e))) => break Err(anyhow::anyhow!(e)),
                Ok(None) | Err(_) => break Ok((name.clone(), peak)),
            }
        };
        drop(capture);
        emit(0.0, "");
        result
    }

    pub fn say(&self, text: String) {
        if !self.send(EngineCmd::Say(text)) {
            self.log(LogLevel::Warn, "Start the director first");
        }
    }

    pub fn set_quiet(&self, quiet: bool) {
        if quiet {
            let _ = self.inner.overlay_tx.send(OverlayCommand::Interrupt);
        }
        self.send(EngineCmd::Quiet(quiet));
        self.refresh_status(|st| st.quiet = quiet);
    }

    /// Called by the local server when the overlay page reports something.
    pub fn overlay_event(&self, ev: OverlayEvent) {
        match &ev {
            OverlayEvent::Hello => self.log(LogLevel::Info, "Overlay connected"),
            OverlayEvent::Error { text } => self.log(LogLevel::Error, format!("Overlay: {text}")),
            _ => {}
        }
        self.send(EngineCmd::Overlay(ev));
    }

    /// What a newly connected overlay should do right away.
    pub fn session_command(&self) -> Option<OverlayCommand> {
        self.inner
            .session_wanted
            .lock()
            .unwrap()
            .map(|mic| OverlayCommand::StartSession { mic })
    }

    pub fn overlay_url(&self, look: &str) -> String {
        let s = self.settings();
        format!(
            "http://127.0.0.1:{}/overlay?k={}&look={}",
            s.server_port, s.overlay_key, look
        )
    }

    /// Quick check that the Claude key and model work. Returns the reply and how long it took.
    pub async fn test_claude(&self) -> anyhow::Result<(String, u64)> {
        let key = secrets::get(SecretKey::Anthropic)
            .ok_or_else(|| anyhow::anyhow!("no Claude API key saved"))?;
        let s = self.settings();
        let req = BrainRequest {
            model: s.fast_model.clone(),
            effort: Some(s.fast_effort.clone()),
            max_tokens: 60,
            system: brain::system_prompt(&s, &s.preset()),
            images: vec![],
            text: "Say a one-sentence hello to the viewers to test your microphone.".into(),
        };
        let t0 = Instant::now();
        let reply = brain::stream_reply(&self.inner.http, &key, &req, |_| {}).await?;
        Ok((reply, t0.elapsed().as_millis() as u64))
    }

    /// The saved Anam persona (to check the key and persona ID, and show its face and voice).
    pub async fn anam_persona(&self) -> anyhow::Result<serde_json::Value> {
        let key = secrets::get(SecretKey::Anam)
            .ok_or_else(|| anyhow::anyhow!("no Anam API key saved"))?;
        let s = self.settings();
        if s.anam_persona_id.trim().is_empty() {
            anyhow::bail!("set your Anam persona ID first");
        }
        crate::anam::fetch_persona(&self.inner.http, &key, &s.anam_persona_id).await
    }

    pub async fn test_obs(&self) -> anyhow::Result<String> {
        let s = self.settings();
        let obs = Obs::connect(
            &s.obs.host,
            s.obs.port,
            secrets::get(SecretKey::ObsPassword),
        )
        .await?;
        let img = obs.program_screenshot(640).await?;
        Ok(format!(
            "Connected to OBS. Program output is {}x{} (scaled).",
            img.width(),
            img.height()
        ))
    }

    fn send(&self, cmd: EngineCmd) -> bool {
        self.inner
            .cmd_tx
            .lock()
            .unwrap()
            .as_ref()
            .map(|tx| tx.send(cmd).is_ok())
            .unwrap_or(false)
    }

    fn refresh_status(&self, f: impl FnOnce(&mut Status)) {
        self.inner.update_status(f);
    }
}

impl Inner {
    pub(crate) fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    fn emit(&self, ev: UiEvent) {
        let _ = self.ui_tx.send(ev);
    }

    fn log(&self, level: LogLevel, text: String) {
        match level {
            LogLevel::Error => tracing::error!("{text}"),
            LogLevel::Warn => tracing::warn!("{text}"),
            LogLevel::Info => tracing::info!("{text}"),
        }
        self.emit(UiEvent::Log { level, text });
    }

    fn update_status(&self, f: impl FnOnce(&mut Status)) {
        let st = {
            let mut st = self.status.lock().unwrap();
            f(&mut st);
            st.overlay_connected = self.overlay_clients.load(Ordering::Relaxed) > 0;
            st.clone()
        };
        self.emit(UiEvent::Status(st));
    }

    fn set_session(&self, mic: Option<bool>) {
        let prev = std::mem::replace(&mut *self.session_wanted.lock().unwrap(), mic);
        match (prev, mic) {
            (_, Some(mic)) => {
                let _ = self.overlay_tx.send(OverlayCommand::StartSession { mic });
            }
            (Some(_), None) => {
                let _ = self.overlay_tx.send(OverlayCommand::StopSession);
            }
            (None, None) => {}
        }
    }

    fn logger(self: &Arc<Self>) -> Logger {
        let me = self.clone();
        Arc::new(move |level, text| me.log(level, text))
    }
}

// ---------------------------------------------------------------------------------------------
// The run loop
// ---------------------------------------------------------------------------------------------

struct FeedTrack {
    label: String,
    latest: Option<Frame>,
    /// Thumbnail at the moment the host last talked about this feed.
    comment_thumb: Option<Vec<u8>>,
    last_comment_at: f64,
    ok: bool,
}

struct CaptureResult {
    label: String,
    frame: Result<Frame, String>,
}

struct CaptureMsg {
    feeds: Vec<CaptureResult>,
    obs_connected: bool,
}

struct LineDone {
    id: String,
    text: String,
    skipped: bool,
    error: Option<String>,
}

struct Speaking {
    id: String,
    source: LineSource,
    generating: bool,
    est_end: f64,
    overlay_done: bool,
    /// Feed the line was about, with the thumbnail it was based on.
    focus: Option<(usize, Vec<u8>)>,
    /// The first words have arrived ("Thinking…" until then, "Speaking…" after).
    text_started: Arc<AtomicBool>,
}

/// The host looked at a feed (it spoke about it, or decided there was nothing to say): from now on
/// changes on that feed are measured against this picture.
fn mark_seen(feeds: &mut [FeedTrack], focus: Option<(usize, Vec<u8>)>, t: f64) {
    if let Some((i, thumb)) = focus {
        if let Some(track) = feeds.get_mut(i) {
            track.comment_thumb = Some(thumb);
            track.last_comment_at = t;
        }
    }
}

/// Shown in the log when Claude decides there's nothing worth saying.
fn skip_note(source: LineSource) -> &'static str {
    match source {
        LineSource::Screen => "The host looked at the screen and had nothing new to say",
        LineSource::Chat => "The host read chat and found nothing to answer",
        LineSource::Bridge => "The host had nothing to add about the feeds and chat",
        LineSource::Filler => "The host had nothing to fill the silence with",
        LineSource::Host | LineSource::Manual => "The host chose not to reply",
    }
}

/// The co-host mic while it records. Dropping it stops the recording.
struct MicRun {
    /// The `mic_device` setting it was started for.
    setting: String,
    _capture: mic::Capture,
    forward: JoinHandle<()>,
}

impl Drop for MicRun {
    fn drop(&mut self) {
        self.forward.abort();
    }
}

/// Starts, switches or stops the co-host mic to match the settings (mic only with the avatar on).
fn sync_mic(inner: &Arc<Inner>, run: &mut Option<MicRun>, s: &Settings) {
    inner
        .mic_pause
        .store(s.mic_pause_while_host_talks, Ordering::Relaxed);
    let wanted = s.mic_mode && !s.dry_run;
    if !wanted {
        if run.take().is_some() {
            inner.emit(UiEvent::MicLevel {
                level: 0.0,
                paused: false,
                device: String::new(),
                test: false,
            });
        }
        return;
    }
    if run.as_ref().is_some_and(|r| r.setting == s.mic_device) {
        return;
    }
    *run = None; // close the old mic before opening another
    let (tx, rx) = mpsc::channel(64);
    match mic::start(&s.mic_device, tx) {
        Ok(capture) => {
            if capture.fell_back {
                inner.log(
                    LogLevel::Warn,
                    format!(
                        "Microphone \"{}\" not found; using the Windows default \"{}\" instead",
                        s.mic_device, capture.device
                    ),
                );
            }
            inner.log(
                LogLevel::Info,
                format!(
                    "Co-host mic: listening to \"{}\" (shared, OBS can use it too){}",
                    capture.device,
                    if s.mic_pause_while_host_talks {
                        ", paused while the host talks"
                    } else {
                        ""
                    }
                ),
            );
            let forward = tokio::spawn(forward_mic(inner.clone(), capture.device.clone(), rx));
            *run = Some(MicRun {
                setting: s.mic_device.clone(),
                _capture: capture,
                forward,
            });
        }
        Err(e) => inner.log(LogLevel::Error, format!("Co-host mic: {e:#}")),
    }
}

/// Passes mic sound on to the overlay (unless paused while the host talks) and reports the level.
async fn forward_mic(inner: Arc<Inner>, device: String, mut rx: mpsc::Receiver<mic::MicMsg>) {
    let (mut window, mut paused_any, mut warned) = (0f32, false, false);
    let mut last = Instant::now();
    while let Some(msg) = rx.recv().await {
        match msg {
            mic::MicMsg::Chunk(c) => {
                let paused = inner.mic_pause.load(Ordering::Relaxed)
                    && inner.host_talking.load(Ordering::Relaxed);
                if !paused {
                    let _ = inner.mic_tx.send(Arc::new(mic::to_bytes(&c)));
                }
                window = window.max(mic::level(&c));
                paused_any |= paused;
                if last.elapsed() >= Duration::from_millis(150) {
                    inner.emit(UiEvent::MicLevel {
                        level: window,
                        paused: paused_any,
                        device: device.clone(),
                        test: false,
                    });
                    (window, paused_any) = (0.0, false);
                    last = Instant::now();
                }
            }
            mic::MicMsg::Error(e) => {
                if !warned {
                    warned = true;
                    inner.log(LogLevel::Warn, e);
                }
            }
        }
    }
}

struct Tasks {
    capture: Option<JoinHandle<()>>,
    twitch: Option<(String, JoinHandle<()>)>,
    youtube: Option<(String, JoinHandle<()>)>,
    kick: Option<(String, JoinHandle<()>)>,
}

impl Drop for Tasks {
    fn drop(&mut self) {
        if let Some(t) = self.capture.take() {
            t.abort();
        }
        if let Some((_, t)) = self.twitch.take() {
            t.abort();
        }
        if let Some((_, t)) = self.youtube.take() {
            t.abort();
        }
        if let Some((_, t)) = self.kick.take() {
            t.abort();
        }
    }
}

async fn run(inner: Arc<Inner>, mut cmd_rx: mpsc::UnboundedReceiver<EngineCmd>) {
    let t0 = Instant::now();
    let now = || t0.elapsed().as_secs_f64();
    let log = inner.logger();
    let mut settings = inner.settings();
    let mut preset = settings.preset();

    let (chat_tx, mut chat_rx) = mpsc::channel::<IncomingChat>(512);
    let (cap_tx, mut cap_rx) = mpsc::channel::<CaptureMsg>(8);
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<LineDone>();
    let (summary_tx, mut summary_rx) = mpsc::unbounded_channel::<String>();

    let mut tasks = Tasks {
        capture: None,
        twitch: None,
        youtube: None,
        kick: None,
    };
    restart_capture(&mut tasks, &settings, cap_tx.clone(), log.clone());
    sync_chat(&inner, &mut tasks, &settings, &chat_tx, &log);
    let mut mic_run: Option<MicRun> = None;
    sync_mic(&inner, &mut mic_run, &settings);

    let mut memory = Memory::default();
    let mut feeds: Vec<FeedTrack> = Vec::new();
    let mut manual: VecDeque<String> = VecDeque::new();
    let mut host: VecDeque<String> = VecDeque::new();
    let mut quiet = false;
    let mut speaking: Option<Speaking> = None;
    let mut last_line_end = -1000.0_f64;
    // When the host last actually said something ("Say something after" counts from here).
    let mut last_spoken = -1000.0_f64;
    let mut skips_in_row = 0u32;
    let mut pause_until = 0.0_f64;
    let mut errors_in_row = 0u32;
    let mut chat_id = 0u64;
    let mut last_summary = 0.0_f64;
    let mut summary_inflight = false;
    let mut restart_session_at: Option<f64> = None;
    let mut last_status = -10.0_f64;
    let mut clock = SessionClock::default();
    // The avatar can't speak until its session is live; lines wait for it (not in test mode).
    let mut avatar_live = false;
    let (conc_tx, mut conc_rx) = mpsc::unbounded_channel::<Option<u32>>();
    let mut concurrency_asked = false;

    inner.log(
        LogLevel::Info,
        format!(
            "Director started: {} ({}){}",
            preset.name,
            brain::language_name(&settings.language),
            if settings.dry_run {
                ", TEST MODE (no avatar)"
            } else {
                ""
            }
        ),
    );
    if !settings.dry_run {
        inner.set_session(Some(settings.mic_mode));
        if inner.overlay_clients.load(Ordering::Relaxed) == 0 {
            inner.log(
                LogLevel::Warn,
                "No overlay connected yet: add the overlay URL as a Browser Source in OBS".into(),
            );
        }
    }

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            Some(cmd) = cmd_rx.recv() => match cmd {
                EngineCmd::Say(text) => manual.push_back(text),
                EngineCmd::Quiet(q) => {
                    quiet = q;
                    inner.log(LogLevel::Info, if q { "Quiet: the host won't speak".into() } else { "The host can speak again".into() });
                }
                EngineCmd::SettingsChanged => {
                    let new = inner.settings();
                    let new_preset = new.preset();
                    let capture_changed = new_preset.look_at != preset.look_at
                        || new_preset.screen_interval_secs != preset.screen_interval_secs
                        || new.feeds != settings.feeds
                        || new.obs != settings.obs;
                    if new.dry_run != settings.dry_run {
                        avatar_live = false;
                        inner.set_session(if new.dry_run { None } else { Some(new.mic_mode) });
                    } else if !new.dry_run && new.mic_mode != settings.mic_mode {
                        avatar_live = false;
                        inner.set_session(Some(new.mic_mode));
                    }
                    if new_preset.id != preset.id {
                        inner.log(LogLevel::Info, format!("Preset: {}", new_preset.name));
                    }
                    settings = new;
                    preset = new_preset;
                    if capture_changed {
                        feeds.clear();
                        restart_capture(&mut tasks, &settings, cap_tx.clone(), log.clone());
                    }
                    sync_chat(&inner, &mut tasks, &settings, &chat_tx, &log);
                    sync_mic(&inner, &mut mic_run, &settings);
                }
                EngineCmd::Overlay(ev) => match ev {
                    OverlayEvent::SpeechDone { id } => {
                        if let Some(sp) = speaking.as_mut() {
                            if id.as_deref().map(|i| i == sp.id).unwrap_or(true) {
                                sp.overlay_done = true;
                            }
                        }
                    }
                    OverlayEvent::HostSaid { text } => {
                        if settings.mic_mode && !text.trim().is_empty() {
                            host.push_back(text);
                        }
                    }
                    OverlayEvent::SessionStarted => {
                        let handover = matches!(clock.phase, crate::session::Phase::Swapping { .. });
                        restart_session_at = None;
                        avatar_live = true;
                        clock.on_started(now());
                        inner.update_status(|st| st.avatar_live = true);
                        inner.log(LogLevel::Info, if handover { "Switched to a fresh avatar session".into() } else { "Avatar is live".into() });
                    }
                    OverlayEvent::SessionEnded { reason } => {
                        avatar_live = false;
                        inner.update_status(|st| st.avatar_live = false);
                        if let Some(limit) = clock.on_ended(now(), &settings) {
                            inner.log(LogLevel::Info, format!("Detected your plan's session length: {} minutes", (limit / 60.0).round()));
                        }
                        if !settings.dry_run && inner.session_wanted.lock().unwrap().is_some() {
                            inner.log(LogLevel::Warn, format!("Avatar session ended ({reason}); restarting"));
                            restart_session_at = Some(now() + 2.0);
                        }
                    }
                    OverlayEvent::HandoverReady => {
                        clock.on_ready();
                        inner.log(LogLevel::Info, "Next avatar session is ready; swapping at the next pause".into());
                    }
                    OverlayEvent::HandoverFailed { reason } => {
                        clock.on_failed(&reason);
                        inner.log(
                            LogLevel::Warn,
                            if clock.seamless_unavailable {
                                format!("Seamless handover isn't possible on this plan ({reason}); using quick restarts")
                            } else {
                                format!("Seamless handover failed ({reason}); doing a quick restart this time")
                            },
                        );
                    }
                    OverlayEvent::Hello | OverlayEvent::Error { .. } => {}
                },
            },

            Some(m) = chat_rx.recv() => {
                chat_id += 1;
                let msg = ChatMessage { id: chat_id, platform: m.platform, author: m.author, text: m.text, at: now() };
                inner.emit(UiEvent::Chat { message: msg.clone() });
                memory.add_chat(msg);
            }

            Some(cap) = cap_rx.recv() => {
                if feeds.len() != cap.feeds.len() || feeds.iter().zip(&cap.feeds).any(|(f, c)| f.label != c.label) {
                    feeds = cap.feeds.iter().map(|c| FeedTrack {
                        label: c.label.clone(), latest: None, comment_thumb: None, last_comment_at: -1000.0, ok: false,
                    }).collect();
                }
                let mut scores = Vec::new();
                for (track, res) in feeds.iter_mut().zip(cap.feeds) {
                    match res.frame {
                        Ok(frame) => { track.latest = Some(frame); track.ok = true; }
                        Err(_) => { track.ok = false; }
                    }
                    scores.push(FeedScore { label: track.label.clone(), change: change_since_comment(track), ok: track.ok });
                }
                inner.emit(UiEvent::FeedScores { scores });
                inner.update_status(|st| st.obs_connected = cap.obs_connected);
            }

            Some(done) = done_rx.recv() => {
                let t = now();
                if let Some(sp) = speaking.as_mut().filter(|sp| sp.id == done.id) {
                    sp.generating = false;
                    if let Some(err) = done.error {
                        errors_in_row += 1;
                        let wait = if errors_in_row >= 3 { 30.0 } else { 5.0 };
                        inner.log(LogLevel::Error, format!("{err} (pausing {wait:.0}s)"));
                        pause_until = t + wait;
                        speaking = None;
                    } else if done.skipped || done.text.trim().is_empty() {
                        errors_in_row = 0;
                        skips_in_row += 1;
                        // It looked and had nothing to say. Count this picture as seen, so the same
                        // change doesn't make it ask again and again.
                        mark_seen(&mut feeds, sp.focus.take(), t);
                        inner.log(LogLevel::Info, skip_note(sp.source).into());
                        speaking = None;
                        // Try again a bit sooner than a full gap; back off if it keeps having nothing.
                        last_line_end = t - preset.min_gap_secs as f64 * 0.5;
                        if skips_in_row >= 3 {
                            pause_until = pause_until.max(t + (preset.min_gap_secs as f64).max(10.0));
                        }
                    } else {
                        errors_in_row = 0;
                        skips_in_row = 0;
                        let words = done.text.split_whitespace().count() as f64;
                        sp.est_end = t + words / WORDS_PER_SEC * 0.85;
                        mark_seen(&mut feeds, sp.focus.take(), t);
                        memory.add_line(t, sp.source, done.text);
                    }
                }
            }

            Some(c) = conc_rx.recv() => {
                clock.concurrency = c;
                if let Some(c) = c {
                    let strategy = clock.strategy(&settings);
                    inner.log(LogLevel::Info, format!(
                        "Anam plan allows {c} session(s) at once; session handover: {} (about {} min per session)",
                        strategy.label(), (clock.limit(&settings) / 60.0).round()
                    ));
                }
            }

            Some(summary) = summary_rx.recv() => {
                summary_inflight = false;
                if !summary.trim().is_empty() {
                    memory.summary = summary;
                    memory.since_summary = 0;
                }
            }

            _ = tick.tick() => {
                let t = now();

                // Avatar keep-alive
                if let Some(at) = restart_session_at {
                    if t >= at {
                        restart_session_at = None;
                        avatar_live = false;
                        inner.set_session(Some(settings.mic_mode));
                    }
                }

                // Ask Anam once how many sessions the plan allows (decides seamless vs quick restart).
                if !settings.dry_run && !concurrency_asked {
                    concurrency_asked = true;
                    let (inner2, tx) = (inner.clone(), conc_tx.clone());
                    tokio::spawn(async move {
                        let limit = match secrets::get(SecretKey::Anam) {
                            Some(key) => crate::anam::concurrency_limit(&inner2.http, &key).await.ok(),
                            None => None,
                        };
                        let _ = tx.send(limit);
                    });
                }

                // Stay ahead of the session time limit.
                if !settings.dry_run {
                    match clock.tick(t, &settings, speaking.is_some()) {
                        Some(ClockAction::Prepare) => {
                            inner.log(LogLevel::Info, "Session limit coming up: starting the next avatar session in the background".into());
                            let _ = inner.overlay_tx.send(OverlayCommand::PrepareHandover { mic: settings.mic_mode });
                        }
                        Some(ClockAction::Commit) => {
                            if let Some(sp) = speaking.as_mut() {
                                sp.overlay_done = true; // the old session is closing; don't wait for it
                            }
                            let _ = inner.overlay_tx.send(OverlayCommand::CommitHandover);
                        }
                        Some(ClockAction::Restart) => {
                            inner.log(LogLevel::Info, "Session limit coming up: quick restart between sentences".into());
                            if let Some(sp) = speaking.as_mut() {
                                sp.overlay_done = true;
                            }
                            avatar_live = false;
                            inner.set_session(Some(settings.mic_mode));
                        }
                        Some(ClockAction::Cancel) => {
                            inner.log(LogLevel::Warn, "Next avatar session was too slow to start; doing a quick restart instead".into());
                            let _ = inner.overlay_tx.send(OverlayCommand::CancelHandover);
                        }
                        None => {}
                    }
                }

                // Has the current line finished?
                if let Some(sp) = &speaking {
                    let finished = !sp.generating
                        && (settings.dry_run && t >= sp.est_end
                            || !settings.dry_run && (sp.overlay_done || t >= sp.est_end + 4.0));
                    if finished {
                        speaking = None;
                        last_line_end = t;
                        last_spoken = t;
                    }
                }
                // For the mic pause option: talking, plus a moment after (the last words still play).
                inner.host_talking.store(speaking.is_some() || t < last_line_end + 0.6, Ordering::Relaxed);

                if t - last_status >= 1.0 {
                    last_status = t;
                    let rate = memory.chat_rate_per_min(t);
                    let is_speaking = speaking.is_some();
                    let thinking = speaking.as_ref().is_some_and(|sp| sp.generating && !sp.text_started.load(Ordering::Relaxed));
                    let left = if settings.dry_run { None } else { clock.secs_left(t, &settings).map(|s| s as u32) };
                    let handover = if settings.dry_run {
                        String::new()
                    } else if clock.concurrency.is_none() && settings.handover_mode == crate::config::HandoverMode::Auto {
                        "detecting".to_string()
                    } else {
                        clock.strategy(&settings).label().to_string()
                    };
                    inner.update_status(|st| {
                        st.chat_rate_per_min = rate;
                        st.speaking = is_speaking;
                        st.thinking = thinking;
                        st.quiet = quiet;
                        st.session_secs_left = left;
                        st.handover = handover;
                    });
                }

                // Running summary with the slow model
                if settings.summary_every_minutes > 0 && !summary_inflight
                    && t - last_summary >= settings.summary_every_minutes as f64 * 60.0
                    && memory.since_summary >= 6
                {
                    last_summary = t;
                    summary_inflight = true;
                    let req = brain::summary_request(&settings, &memory.recent_lines(20), &memory.recent_chat(40), &memory.summary);
                    spawn_summary(inner.clone(), req, summary_tx.clone());
                }

                if quiet || t < pause_until || speaking.is_some() || (!settings.dry_run && (!avatar_live || clock.holds_lines())) {
                    continue;
                }

                let input = decision_input(t, last_line_end, last_spoken, &memory, &feeds, &manual, &host, preset.look_at);
                let Some(action) = algorithm::decide(&input, &preset) else { continue };

                let manual_text = if action == Action::Manual { manual.pop_front() } else { None };
                let host_text = if action == Action::Host {
                    // Merge everything the streamer said since the last reply.
                    let all: Vec<String> = host.drain(..).collect();
                    Some(all.join(" "))
                } else { None };

                let plan = plan_line(t, action, &settings, &preset, &mut memory, &feeds, manual_text.as_deref(), host_text.as_deref());
                let id = uuid::Uuid::new_v4().to_string();
                let text_started = Arc::new(AtomicBool::new(false));
                speaking = Some(Speaking {
                    id: id.clone(),
                    source: plan.source,
                    generating: true,
                    est_end: f64::MAX,
                    overlay_done: false,
                    focus: plan.focus,
                    text_started: text_started.clone(),
                });
                let names = NameGuard::new(&memory.chat);
                spawn_line(inner.clone(), id, plan.source, plan.request, settings.emotion_cues, settings.dry_run, done_tx.clone(), text_started, names);
            }
        }
    }
}

fn change_since_comment(track: &FeedTrack) -> f32 {
    match (&track.comment_thumb, &track.latest) {
        (Some(c), Some(l)) => capture::change_between(c, &l.thumb),
        (None, Some(_)) => 1.0,
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn decision_input(
    t: f64,
    last_line_end: f64,
    last_spoken: f64,
    memory: &Memory,
    feeds: &[FeedTrack],
    manual: &VecDeque<String>,
    host: &VecDeque<String>,
    _look: LookTarget,
) -> DecisionInput {
    let (chat_turns, screen_turns) = memory.turn_mix(8);
    DecisionInput {
        secs_since_last_line: (t - last_line_end) as f32,
        secs_since_spoken: (t - last_spoken) as f32,
        speaking: false,
        has_manual: !manual.is_empty(),
        has_host_speech: !host.is_empty(),
        pending_chat: memory.pending_chat(t).len(),
        chat_rate_per_min: memory.chat_rate_per_min(t),
        feeds: feeds
            .iter()
            .map(|f| FeedState {
                change_since_comment: change_since_comment(f),
                secs_since_comment: (t - f.last_comment_at) as f32,
                available: f.ok && f.latest.is_some(),
            })
            .collect(),
        recent_chat_turns: chat_turns,
        recent_screen_turns: screen_turns,
    }
}

struct LinePlan {
    request: BrainRequest,
    source: LineSource,
    focus: Option<(usize, Vec<u8>)>,
}

#[allow(clippy::too_many_arguments)]
fn plan_line(
    t: f64,
    action: Action,
    s: &Settings,
    p: &Preset,
    memory: &mut Memory,
    feeds: &[FeedTrack],
    manual_text: Option<&str>,
    host_text: Option<&str>,
) -> LinePlan {
    let multi = p.look_at == LookTarget::Feeds && feeds.len() > 1;
    let available: Vec<usize> = (0..feeds.len())
        .filter(|&i| feeds[i].ok && feeds[i].latest.is_some())
        .collect();
    let focus_idx = match action {
        Action::Screen { feed } | Action::Bridge { feed } => Some(feed),
        Action::Filler { feed } => feed,
        // For chat/manual/host, show the feed that changed most recently as context.
        _ => available.iter().copied().max_by(|a, b| {
            change_since_comment(&feeds[*a]).total_cmp(&change_since_comment(&feeds[*b]))
        }),
    }
    .filter(|i| available.contains(i));

    let mut images = Vec::new();
    let mut image_labels = Vec::new();
    if let Some(i) = focus_idx {
        if let Some(f) = &feeds[i].latest {
            images.push(ImageInput {
                label: feeds[i].label.clone(),
                jpeg_base64: f.jpeg_base64.clone(),
            });
            image_labels.push(feeds[i].label.clone());
        }
    }
    // In multi-feed mode, add small overview images of the other feeds so the host can compare.
    let wants_overview = multi
        && matches!(
            action,
            Action::Screen { .. } | Action::Bridge { .. } | Action::Filler { .. }
        );
    if wants_overview {
        for &i in available.iter().filter(|&&i| Some(i) != focus_idx) {
            if let Some(small) = feeds[i]
                .latest
                .as_ref()
                .and_then(|f| f.small_jpeg_base64.clone())
            {
                let label = format!("{} (overview)", feeds[i].label);
                images.push(ImageInput {
                    label: label.clone(),
                    jpeg_base64: small,
                });
                image_labels.push(label);
            }
        }
    }

    let (chat_to_answer, answered_max): (Vec<ChatMessage>, Option<u64>) =
        if matches!(action, Action::Chat | Action::Bridge { .. }) {
            let pending: Vec<ChatMessage> = memory.pending_chat(t).into_iter().cloned().collect();
            let max = pending.iter().map(|m| m.id).max();
            let skip = pending.len().saturating_sub(6);
            (pending.into_iter().skip(skip).collect(), max)
        } else {
            (Vec::new(), None)
        };
    if let Some(max) = answered_max {
        memory.mark_answered(max);
    }

    let source = match action {
        Action::Manual => LineSource::Manual,
        Action::Host => LineSource::Host,
        Action::Screen { .. } => LineSource::Screen,
        Action::Chat => LineSource::Chat,
        Action::Bridge { .. } => LineSource::Bridge,
        Action::Filler { .. } => LineSource::Filler,
    };
    let focus_label = focus_idx.map(|i| {
        if p.look_at == LookTarget::ObsProgram {
            "the screen".to_string()
        } else {
            format!("the feed \"{}\"", feeds[i].label)
        }
    });
    let recent_chat = memory.recent_chat(12);
    let recent_lines = memory.recent_lines(6);
    let ctx = PromptContext {
        action,
        feed_labels: if multi {
            feeds.iter().map(|f| f.label.clone()).collect()
        } else {
            vec![]
        },
        image_labels,
        focus_feed: focus_label,
        chat_to_answer: chat_to_answer.iter().collect(),
        recent_chat,
        recent_lines,
        summary: &memory.summary,
        manual_text,
        host_text,
        elapsed_minutes: t / 60.0,
    };
    let text = brain::user_prompt(&ctx);
    let focus = match action {
        Action::Screen { .. } | Action::Bridge { .. } | Action::Filler { .. } => {
            focus_idx.and_then(|i| feeds[i].latest.as_ref().map(|f| (i, f.thumb.clone())))
        }
        _ => None,
    };
    LinePlan {
        request: BrainRequest {
            model: s.fast_model.clone(),
            effort: Some(s.fast_effort.clone()),
            max_tokens: p.max_words * 3 + 40,
            system: brain::system_prompt(s, p),
            images,
            text,
        },
        source,
        focus,
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_line(
    inner: Arc<Inner>,
    id: String,
    source: LineSource,
    req: BrainRequest,
    allow_cues: bool,
    dry_run: bool,
    done_tx: mpsc::UnboundedSender<LineDone>,
    text_started: Arc<AtomicBool>,
    names: NameGuard,
) {
    tokio::spawn(async move {
        let Some(key) = secrets::get(SecretKey::Anthropic) else {
            let _ = done_tx.send(LineDone {
                id,
                text: String::new(),
                skipped: false,
                error: Some("Claude API key missing".into()),
            });
            return;
        };
        let t0 = Instant::now();
        let mut pending = String::new();
        let mut spoken = String::new();
        let mut started = false;
        let mut skipped = false;
        let mut latency = None;
        let mut cleaner = SpeechCleaner::new(allow_cues);
        // Swaps full usernames (read off the screen) for the short name, word by word.
        let mut guard = names;

        let mut emit_text =
            |chunk: &str, spoken: &mut String, started: &mut bool, latency: &mut Option<u64>| {
                if !*started {
                    *started = true;
                    *latency = Some(t0.elapsed().as_millis() as u64);
                    if !dry_run {
                        let _ = inner
                            .overlay_tx
                            .send(OverlayCommand::SayStart { id: id.clone() });
                    }
                }
                let clean = cleaner.push(chunk);
                if clean.is_empty() {
                    return;
                }
                text_started.store(true, Ordering::Relaxed);
                spoken.push_str(&clean);
                if !dry_run {
                    let _ = inner.overlay_tx.send(OverlayCommand::SayChunk {
                        id: id.clone(),
                        text: clean,
                    });
                }
                inner.emit(UiEvent::Line {
                    id: id.clone(),
                    source,
                    text: spoken.clone(),
                    done: false,
                    latency_ms: *latency,
                });
            };

        let result = brain::stream_reply(&inner.http, &key, &req, |piece| {
            if skipped {
                return;
            }
            if started {
                let piece = guard.push(piece);
                emit_text(&piece, &mut spoken, &mut started, &mut latency);
                return;
            }
            // Hold back the first few characters until we know it isn't "[SKIP]".
            pending.push_str(piece);
            let head = pending.trim_start();
            if head.starts_with(SKIP_TOKEN) || head.starts_with("[SKIP") {
                skipped = true;
            } else if head.len() >= SKIP_TOKEN.len() || !SKIP_TOKEN.starts_with(head) {
                let buffered = std::mem::take(&mut pending);
                emit_text(
                    &guard.push(buffered.trim_start()),
                    &mut spoken,
                    &mut started,
                    &mut latency,
                );
            }
        })
        .await;

        if !started && !skipped && !pending.trim().is_empty() {
            let buffered = std::mem::take(&mut pending);
            let text = guard.push(buffered.trim());
            emit_text(&text, &mut spoken, &mut started, &mut latency);
        }
        if started {
            let last_word = guard.finish();
            emit_text(&last_word, &mut spoken, &mut started, &mut latency);
        }
        if started && !dry_run {
            let _ = inner
                .overlay_tx
                .send(OverlayCommand::SayEnd { id: id.clone() });
        }
        let error = result.err().map(|e| e.to_string());
        if started {
            inner.emit(UiEvent::Line {
                id: id.clone(),
                source,
                text: spoken.clone(),
                done: true,
                latency_ms: latency,
            });
        }
        let _ = done_tx.send(LineDone {
            id,
            text: spoken,
            skipped,
            error,
        });
    });
}

fn spawn_summary(inner: Arc<Inner>, req: BrainRequest, tx: mpsc::UnboundedSender<String>) {
    tokio::spawn(async move {
        let out = match secrets::get(SecretKey::Anthropic) {
            Some(key) => match brain::stream_reply(&inner.http, &key, &req, |_| {}).await {
                Ok(text) => text,
                Err(e) => {
                    inner.log(LogLevel::Warn, format!("Summary failed: {e}"));
                    String::new()
                }
            },
            None => String::new(),
        };
        let _ = tx.send(out);
    });
}

// ---------------------------------------------------------------------------------------------
// Background tasks
// ---------------------------------------------------------------------------------------------

enum Target {
    Program,
    ObsSource(String),
    Window(String),
}

fn restart_capture(tasks: &mut Tasks, s: &Settings, tx: mpsc::Sender<CaptureMsg>, log: Logger) {
    if let Some(t) = tasks.capture.take() {
        t.abort();
    }
    let preset = s.preset();
    let targets: Vec<(String, Target)> = match preset.look_at {
        LookTarget::ObsProgram => vec![("the screen".into(), Target::Program)],
        LookTarget::Feeds => s
            .feeds
            .iter()
            .filter(|f| f.enabled)
            .map(|f| {
                let label = if f.label.trim().is_empty() {
                    "feed".to_string()
                } else {
                    f.label.trim().to_string()
                };
                let target = match &f.kind {
                    FeedKind::Window { title_contains } => Target::Window(title_contains.clone()),
                    FeedKind::ObsSource { source_name } => Target::ObsSource(source_name.clone()),
                };
                (label, target)
            })
            .collect(),
    };
    if targets.is_empty() {
        log(LogLevel::Warn, "No feeds set up: add some in the Feeds tab (or use a preset that watches the OBS output)".into());
    }
    let interval = Duration::from_secs_f32(preset.screen_interval_secs.max(1.0));
    let obs_settings = s.obs.clone();
    tasks.capture = Some(tokio::spawn(capture_loop(
        targets,
        interval,
        obs_settings,
        tx,
        log,
    )));
}

async fn capture_loop(
    targets: Vec<(String, Target)>,
    interval: Duration,
    obs_settings: crate::config::ObsSettings,
    tx: mpsc::Sender<CaptureMsg>,
    log: Logger,
) {
    let needs_obs = targets
        .iter()
        .any(|(_, t)| matches!(t, Target::Program | Target::ObsSource(_)));
    let multi = targets.len() > 1;
    let width = if multi {
        960
    } else {
        capture::SEND_WIDTH_SINGLE
    };
    let mut obs: Option<Obs> = None;
    let mut next_obs_try = Instant::now();
    let mut obs_warned = false;
    let mut failing: std::collections::HashSet<String> = Default::default();

    loop {
        if needs_obs && obs.is_none() && Instant::now() >= next_obs_try {
            match Obs::connect(
                &obs_settings.host,
                obs_settings.port,
                secrets::get(SecretKey::ObsPassword),
            )
            .await
            {
                Ok(o) => {
                    log(LogLevel::Info, "Connected to OBS".into());
                    obs = Some(o);
                    obs_warned = false;
                }
                Err(e) => {
                    if !obs_warned {
                        log(LogLevel::Warn, format!("OBS: {e}"));
                        obs_warned = true;
                    }
                    next_obs_try = Instant::now() + Duration::from_secs(10);
                }
            }
        }

        let mut results = Vec::with_capacity(targets.len());
        for (label, target) in &targets {
            let img: anyhow::Result<image::DynamicImage> = match target {
                Target::Program => match &obs {
                    Some(o) => o.program_screenshot(width).await,
                    None => Err(anyhow::anyhow!("OBS not connected")),
                },
                Target::ObsSource(name) => match &obs {
                    Some(o) => o.source_screenshot(name, width).await,
                    None => Err(anyhow::anyhow!("OBS not connected")),
                },
                Target::Window(title) => {
                    let title = title.clone();
                    tokio::task::spawn_blocking(move || capture::window::capture(&title))
                        .await
                        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                }
            };
            if img.is_err()
                && matches!(target, Target::Program | Target::ObsSource(_))
                && obs.is_some()
            {
                // The OBS connection may have dropped; reconnect next round.
                obs = None;
                next_obs_try = Instant::now();
            }
            let frame = match img {
                Ok(img) => tokio::task::spawn_blocking(move || {
                    capture::prepare_with_overview(&img, width, multi)
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            match &frame {
                Err(e) if failing.insert(label.clone()) => {
                    log(LogLevel::Warn, format!("Can't capture \"{label}\": {e}"))
                }
                Ok(_) if failing.remove(label) => {
                    log(LogLevel::Info, format!("Capturing \"{label}\" again"))
                }
                _ => {}
            }
            results.push(CaptureResult {
                label: label.clone(),
                frame,
            });
        }
        if tx
            .send(CaptureMsg {
                feeds: results,
                obs_connected: obs.is_some(),
            })
            .await
            .is_err()
        {
            return;
        }
        tokio::time::sleep(interval).await;
    }
}

fn sync_chat(
    inner: &Arc<Inner>,
    tasks: &mut Tasks,
    s: &Settings,
    tx: &mpsc::Sender<IncomingChat>,
    log: &Logger,
) {
    // A chat that's switched off on the Live tab is treated like an empty channel: its reader stops.
    let twitch = if s.chat_twitch {
        s.twitch_channel.trim().to_string()
    } else {
        String::new()
    };
    if tasks
        .twitch
        .as_ref()
        .map(|(c, _)| c != &twitch)
        .unwrap_or(!twitch.is_empty())
    {
        if let Some((_, t)) = tasks.twitch.take() {
            t.abort();
        }
        if !twitch.is_empty() {
            tasks.twitch = Some((
                twitch.clone(),
                chat::twitch::spawn(twitch, tx.clone(), log.clone()),
            ));
        }
    }
    let yt = if s.chat_youtube {
        s.youtube_video.trim().to_string()
    } else {
        String::new()
    };
    if tasks
        .youtube
        .as_ref()
        .map(|(v, _)| v != &yt)
        .unwrap_or(!yt.is_empty())
    {
        if let Some((_, t)) = tasks.youtube.take() {
            t.abort();
        }
        if !yt.is_empty() {
            match secrets::get(SecretKey::YoutubeApiKey) {
                Some(key) => {
                    tasks.youtube = Some((
                        yt.clone(),
                        chat::youtube::spawn(yt, key, tx.clone(), log.clone()),
                    ))
                }
                None => log(
                    LogLevel::Warn,
                    "YouTube chat needs a YouTube API key in Settings".into(),
                ),
            }
        }
    }
    let kick_channel = if s.chat_kick {
        s.kick_channel.trim().to_string()
    } else {
        String::new()
    };
    // Restart the reader when any of its settings change.
    let kick_id = if kick_channel.is_empty() {
        String::new()
    } else {
        format!(
            "{kick_channel}|{}|{}",
            s.kick_chatroom_id,
            s.kick_chat_key.trim()
        )
    };
    if tasks
        .kick
        .as_ref()
        .map(|(k, _)| k != &kick_id)
        .unwrap_or(!kick_id.is_empty())
    {
        if let Some((_, t)) = tasks.kick.take() {
            t.abort();
        }
        if !kick_id.is_empty() {
            let slug = chat::kick::normalize_slug(&kick_channel);
            // A manual ID wins; otherwise use the remembered lookup for this channel, if any.
            let remembered = s
                .kick_chatroom_found
                .split_once(':')
                .filter(|(found_slug, _)| *found_slug == slug)
                .and_then(|(_, id)| id.parse::<u64>().ok())
                .unwrap_or(0);
            let cfg = chat::kick::KickConfig {
                channel: kick_channel,
                chatroom_id: if s.kick_chatroom_id > 0 {
                    s.kick_chatroom_id
                } else {
                    remembered
                },
                key: s.kick_chat_key.clone(),
            };
            let inner2 = inner.clone();
            let remember: chat::kick::OnResolved = Box::new(move |slug, id| {
                let mut s = inner2.settings();
                s.kick_chatroom_found = format!("{slug}:{id}");
                if let Err(e) = s.save(&inner2.settings_path) {
                    inner2.log(LogLevel::Warn, format!("Couldn't save settings: {e}"));
                }
                *inner2.settings.write().unwrap() = s;
            });
            tasks.kick = Some((
                kick_id,
                chat::kick::spawn(cfg, tx.clone(), log.clone(), remember),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(thumb: Vec<u8>) -> FeedTrack {
        FeedTrack {
            label: "the screen".into(),
            latest: Some(Frame {
                thumb,
                jpeg_base64: String::new(),
                small_jpeg_base64: None,
                width: 1,
                height: 1,
            }),
            comment_thumb: None,
            last_comment_at: -1000.0,
            ok: true,
        }
    }

    #[test]
    fn a_picture_the_host_looked_at_no_longer_counts_as_new() {
        // The screen changed a lot since the host last talked about it.
        let mut feeds = vec![track(vec![200; 64])];
        feeds[0].comment_thumb = Some(vec![0; 64]);
        assert!(change_since_comment(&feeds[0]) > 0.9);
        // Claude looked at it and had nothing to say (or said something): either way it's seen.
        mark_seen(&mut feeds, Some((0, vec![200; 64])), 42.0);
        assert_eq!(change_since_comment(&feeds[0]), 0.0);
        assert_eq!(feeds[0].last_comment_at, 42.0);
        // A focus on a feed that went away is ignored.
        mark_seen(&mut feeds, Some((5, vec![1; 64])), 50.0);
        mark_seen(&mut feeds, None, 50.0);
        assert_eq!(feeds[0].last_comment_at, 42.0);
    }
}
