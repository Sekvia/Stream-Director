//! Settings (saved as JSON on disk) and presets (stream styles).
//!
//! Secrets such as API keys are NOT stored here: see `secrets.rs`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How the director decides what to talk about next.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Algorithm {
    /// Reacts to what changes on screen; answers chat in the gaps.
    ScreenFirst,
    /// Answers chat first; comments on the screen when chat is quiet.
    ChatFirst,
    /// Alternates between screen and chat using `chat_weight` as the target share of chat turns.
    Balanced,
    /// Like Balanced, but the chat share grows with how busy chat is.
    Adaptive,
    /// Multi-feed coverage (e.g. protests): constant commentary rotating across feeds,
    /// bridging to chat more often the busier chat gets.
    FeedRotation,
}

/// What the director looks at.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LookTarget {
    /// The OBS program output (what viewers see).
    ObsProgram,
    /// The individual feeds listed in Settings > Feeds (browser windows or OBS sources).
    Feeds,
}

/// How readily the host stays silent when it gets a chance to speak (Claude can answer "[SKIP]").
/// The timing settings decide how often it gets a chance; this decides how often it takes it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Pickiness {
    /// Always says something, even a small remark.
    Talkative,
    /// Stays silent only when there's really nothing new.
    #[default]
    Normal,
    /// Speaks when something new or noteworthy happens; lets small or repetitive things pass.
    Reserved,
    /// Speaks only when it has something genuinely interesting; silence is fine.
    Selective,
}

/// How openly the host talks about sensitive topics, and how it talks ("Topics & tone").
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    /// Clean language; heated topics get a short neutral reply or a change of subject.
    FamilyFriendly,
    /// Any topic chat brings up, handled directly and fairly; casual language.
    #[default]
    Open,
    /// 18+: blunt opinions, strong language, dark humour, controversial topics head-on.
    Mature,
}

/// A stream style: personality add-on plus timing and decision rules.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub algorithm: Algorithm,
    pub look_at: LookTarget,
    /// Added to the host personality for this kind of stream.
    pub style_prompt: String,
    /// Seconds between screen captures.
    pub screen_interval_secs: f32,
    /// Minimum silence between two lines.
    pub min_gap_secs: f32,
    /// If nothing triggered a line for this long, say something anyway (0 = never force).
    pub max_gap_secs: f32,
    /// 0..1: how much the picture must change to count as "something happened".
    pub change_threshold: f32,
    /// 0..1: target share of turns that go to chat when chat has something to answer.
    pub chat_weight: f32,
    /// Chat messages per minute that count as "busy chat".
    pub chat_busy_rate: f32,
    /// Upper bound on the length of one line, in words.
    pub max_words: u32,
    /// How readily the host stays silent when it could speak.
    pub pickiness: Pickiness,
    /// How openly it handles sensitive topics, and its language.
    pub tone: Tone,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            id: "custom".into(),
            name: "Custom".into(),
            algorithm: Algorithm::Balanced,
            look_at: LookTarget::ObsProgram,
            style_prompt: String::new(),
            screen_interval_secs: 6.0,
            min_gap_secs: 8.0,
            max_gap_secs: 45.0,
            change_threshold: 0.12,
            chat_weight: 0.4,
            chat_busy_rate: 20.0,
            max_words: 35,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        }
    }
}

/// One thing to watch in feed mode.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Feed {
    pub id: String,
    /// What the host calls it on air, e.g. "Main square, north side (@streamer)".
    pub label: String,
    pub kind: FeedKind,
    pub enabled: bool,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            label: String::new(),
            kind: FeedKind::Window {
                title_contains: String::new(),
            },
            enabled: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FeedKind {
    /// A desktop window whose title contains this text (case-insensitive).
    Window { title_contains: String },
    /// An OBS source by name.
    ObsSource { source_name: String },
}

/// What to do before an avatar session hits its time limit (plan limit, or Anam's 2-hour maximum).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HandoverMode {
    /// Seamless if the plan allows 2+ sessions at once, otherwise a quick restart between sentences.
    #[default]
    Auto,
    /// Start the next session in the background and swap to it between sentences (no gap).
    Seamless,
    /// Restart between sentences (a few seconds without the avatar, but never mid-sentence).
    QuickRestart,
    /// Do nothing early; just reconnect after Anam ends the session.
    Off,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ObsSettings {
    pub host: String,
    pub port: u16,
}

impl Default for ObsSettings {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 4455,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    // --- Anam ---
    pub anam_persona_id: String,
    /// Optional: use a different voice than the persona's saved one.
    pub anam_voice_id: String,
    /// Optional: avatar with a green background, used by the "cutout" look.
    pub cutout_avatar_id: String,
    /// 0 = up to the plan limit.
    pub max_session_seconds: u32,
    pub handover_mode: HandoverMode,
    /// Your plan's conversation length in minutes. 0 = detect automatically.
    pub session_limit_minutes: u32,

    // --- Host ---
    /// The host's core personality, shared by every preset.
    pub host_prompt: String,
    /// ISO 639-1 code, e.g. "en", "bg", "da".
    pub language: String,
    /// Allow Anam emotion cue tags like [happy] in lines.
    pub emotion_cues: bool,

    // --- Claude ---
    pub fast_model: String,
    pub fast_effort: String,
    pub slow_model: String,
    /// Minutes between "what has happened so far" summaries (0 = off).
    pub summary_every_minutes: u32,

    // --- Inputs ---
    pub obs: ObsSettings,
    pub twitch_channel: String,
    /// YouTube live video ID or URL.
    pub youtube_video: String,
    /// Kick channel name.
    pub kick_channel: String,
    /// Which chats to read this stream (Live tab). Channel settings are kept when a chat is switched off.
    pub chat_youtube: bool,
    pub chat_twitch: bool,
    pub chat_kick: bool,
    /// Kick chatroom ID, only needed if looking it up from the channel name fails (0 = automatic).
    pub kick_chatroom_id: u64,
    /// Override for Kick's public chat key, if Kick changes it before an app update (empty = built-in).
    pub kick_chat_key: String,
    /// Remembered chatroom lookup, "channel:id" (filled in automatically).
    pub kick_chatroom_found: String,
    pub feeds: Vec<Feed>,

    // --- Behaviour ---
    pub active_preset: String,
    pub presets: Vec<Preset>,
    /// Text-only test mode: no avatar, lines only appear in the app (saves Anam minutes).
    pub dry_run: bool,
    /// Co-host mode: the host hears your microphone. Stream Director records the mic itself, in
    /// Windows' shared mode, so OBS keeps using it too.
    pub mic_mode: bool,
    /// Microphone for co-host mode, by the name Windows shows; empty = the Windows default mic.
    pub mic_device: String,
    /// Don't pass the mic on while the host is talking. For speakers instead of headphones: stops
    /// the avatar's own voice from going back in through the mic.
    pub mic_pause_while_host_talks: bool,

    // --- App ---
    pub server_port: u16,
    /// Random key in the overlay URL so other web pages can't use the local server.
    pub overlay_key: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            anam_persona_id: String::new(),
            anam_voice_id: String::new(),
            cutout_avatar_id: String::new(),
            max_session_seconds: 0,
            handover_mode: HandoverMode::Auto,
            session_limit_minutes: 0,
            host_prompt: DEFAULT_HOST_PROMPT.into(),
            language: "en".into(),
            emotion_cues: false,
            fast_model: "claude-haiku-5-5".into(),
            fast_effort: "low".into(),
            slow_model: "claude-sonnet-5-5".into(),
            summary_every_minutes: 5,
            obs: ObsSettings::default(),
            twitch_channel: String::new(),
            youtube_video: String::new(),
            kick_channel: String::new(),
            chat_youtube: true,
            chat_twitch: true,
            chat_kick: true,
            kick_chatroom_id: 0,
            kick_chat_key: String::new(),
            kick_chatroom_found: String::new(),
            feeds: Vec::new(),
            active_preset: "just_chatting".into(),
            presets: builtin_presets(),
            dry_run: true,
            mic_mode: false,
            mic_device: String::new(),
            mic_pause_while_host_talks: false,
            server_port: 47800,
            overlay_key: uuid::Uuid::new_v4().simple().to_string(),
        }
    }
}

pub const DEFAULT_HOST_PROMPT: &str = "You are the AI co-host of this live stream: a digital version of the streamer that sits in a corner of the stream and comments live. \
You are witty, warm and curious, with quick, punchy remarks, and you get along well with the viewers.";

impl Settings {
    pub fn load(path: &Path) -> Self {
        let mut s: Settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        s.ensure_builtin_presets();
        if s.overlay_key.is_empty() {
            s.overlay_key = uuid::Uuid::new_v4().simple().to_string();
        }
        s
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp: PathBuf = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// Adds any built-in preset the user doesn't have yet (keeps their edited copies).
    pub fn ensure_builtin_presets(&mut self) {
        for p in builtin_presets() {
            if !self.presets.iter().any(|x| x.id == p.id) {
                self.presets.push(p);
            }
        }
    }

    pub fn preset(&self) -> Preset {
        self.presets
            .iter()
            .find(|p| p.id == self.active_preset)
            .or_else(|| self.presets.first())
            .cloned()
            .unwrap_or_default()
    }
}

pub fn builtin_presets() -> Vec<Preset> {
    vec![
        Preset {
            id: "just_chatting".into(),
            name: "Just chatting".into(),
            algorithm: Algorithm::ChatFirst,
            look_at: LookTarget::ObsProgram,
            style_prompt: "This is a just-chatting stream. Chat is the star: answer viewers by name, ask them questions back, keep the room lively. Mention the screen only when something on it is worth a remark.".into(),
            screen_interval_secs: 10.0,
            min_gap_secs: 6.0,
            max_gap_secs: 60.0,
            change_threshold: 0.2,
            chat_weight: 0.8,
            chat_busy_rate: 15.0,
            max_words: 35,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        },
        Preset {
            id: "browsing".into(),
            name: "Browsing & reacting".into(),
            algorithm: Algorithm::Adaptive,
            look_at: LookTarget::ObsProgram,
            style_prompt: "The streamer is browsing and reacting to news, videos and websites. React to what is on screen like a sharp co-host: read headlines, point out details, add context you are sure of, crack jokes. Never present guesses as facts.".into(),
            screen_interval_secs: 5.0,
            min_gap_secs: 8.0,
            max_gap_secs: 40.0,
            change_threshold: 0.15,
            chat_weight: 0.4,
            chat_busy_rate: 20.0,
            max_words: 35,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        },
        Preset {
            id: "production".into(),
            name: "Film / production".into(),
            algorithm: Algorithm::Balanced,
            look_at: LookTarget::ObsProgram,
            style_prompt: "The streamer is working on films live: editing, Blender, Unreal Engine, behind the scenes. Be a calm, curious co-host: explain what the streamer seems to be doing for viewers, notice progress, ask about creative choices. Fewer jokes, more insight.".into(),
            screen_interval_secs: 8.0,
            min_gap_secs: 15.0,
            max_gap_secs: 90.0,
            change_threshold: 0.18,
            chat_weight: 0.5,
            chat_busy_rate: 15.0,
            max_words: 40,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        },
        Preset {
            id: "gaming".into(),
            name: "Gaming".into(),
            algorithm: Algorithm::ScreenFirst,
            look_at: LookTarget::ObsProgram,
            style_prompt: "This is a gaming stream. React to big moments like a hype co-caster: wins, fails, deaths, loot, boss fights. Keep lines very short and punchy. Do not narrate every small move.".into(),
            screen_interval_secs: 3.0,
            min_gap_secs: 5.0,
            max_gap_secs: 30.0,
            change_threshold: 0.1,
            chat_weight: 0.3,
            chat_busy_rate: 25.0,
            max_words: 20,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        },
        Preset {
            id: "protest".into(),
            name: "Protest multi-view".into(),
            algorithm: Algorithm::FeedRotation,
            look_at: LookTarget::Feeds,
            style_prompt: "This is live coverage of protests shown through several live feeds from different streamers, angles and cities. \
Give constant live commentary: describe what each feed shows right now (crowd size, mood, signs, police presence, movement), compare feeds, and say which feed you are talking about by its label. \
Your stance and tone: EDIT THIS in Presets to describe your view and how you want it expressed. \
Separate what you can see from what you think. Never invent numbers, names or events. When chat tells you something about a feed, attribute it (\"chat says...\") unless you can see it yourself.".into(),
            screen_interval_secs: 4.0,
            min_gap_secs: 3.0,
            max_gap_secs: 12.0,
            change_threshold: 0.05,
            chat_weight: 0.35,
            chat_busy_rate: 30.0,
            max_words: 45,
            pickiness: Pickiness::Normal,
            tone: Tone::Open,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_presets() {
        let dir = std::env::temp_dir().join(format!("sd-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.language = "bg".into();
        s.presets.retain(|p| p.id != "gaming");
        s.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.language, "bg");
        // Missing built-in preset gets restored
        assert!(loaded.presets.iter().any(|p| p.id == "gaming"));
        assert_eq!(loaded.preset().id, "just_chatting");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn old_settings_files_fill_defaults() {
        let s: Settings = serde_json::from_str(r#"{"language":"da"}"#).unwrap();
        assert_eq!(s.language, "da");
        assert_eq!(s.server_port, 47800);
    }
}
