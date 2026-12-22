//! End-to-end test of the live flow with a fake Claude server and a fake overlay:
//! start -> avatar session requested -> manual line streamed to the overlay -> speech done ->
//! a "[SKIP]" reply says nothing -> next line works -> stop.

use axum::routing::post;
use axum::Router;
use director_core::config::{LookTarget, Settings};
use director_core::Director;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

fn sse(text_pieces: &[&str]) -> String {
    let mut out = String::from("event: message_start\ndata: {\"type\":\"message_start\"}\n\n");
    for p in text_pieces {
        let ev = serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": p}});
        out.push_str(&format!("event: content_block_delta\ndata: {ev}\n\n"));
    }
    out.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    out
}

/// Requests from the "always nothing to say" test (its host prompt contains ALWAYSSKIP).
static ALWAYS_SKIP_REQUESTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Requests from the username test (its host prompt contains NAMETEST).
static NAME_REQUESTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

async fn mock_claude(body: String) -> ([(axum::http::HeaderName, &'static str); 1], String) {
    if body.contains("ALWAYSSKIP") {
        ALWAYS_SKIP_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    let reply = if body.contains("SKIPTEST") || body.contains("ALWAYSSKIP") {
        sse(&["[SK", "IP]"])
    } else if body.contains("NAMETEST") {
        NAME_REQUESTS.lock().unwrap().push(body);
        // The host reads the full username off the screen, split over several pieces.
        sse(&["Good point, Ivan", "_BG", "1987", "! Thanks, Ivan_BG1987"])
    } else {
        sse(&["Hello ", "chat, ", "**nice** to ", "see you!"])
    };
    (
        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
        reply,
    )
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_cmd(ws: &mut Ws, within: Duration) -> Option<Value> {
    loop {
        match tokio::time::timeout(within, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return serde_json::from_str(&t).ok(),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

/// Reads one full line from the overlay side. Returns (id, spoken text).
async fn read_line(ws: &mut Ws) -> (String, String) {
    let start = next_cmd(ws, Duration::from_secs(5))
        .await
        .expect("say_start");
    assert_eq!(start["type"], "say_start", "got {start}");
    let id = start["id"].as_str().unwrap().to_string();
    let mut text = String::new();
    loop {
        let c = next_cmd(ws, Duration::from_secs(5))
            .await
            .expect("chunk or end");
        match c["type"].as_str().unwrap() {
            "say_chunk" => text.push_str(c["text"].as_str().unwrap()),
            "say_end" => break,
            other => panic!("unexpected {other}"),
        }
    }
    (id, text)
}

/// One fake Claude server for the whole test run, on its own thread, so it outlives every test
/// (tests run in parallel and share the SD_CLAUDE_URL environment variable).
fn fake_claude_port() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = std_listener.local_addr().unwrap().port();
        std_listener.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(std_listener).unwrap();
                    let app = Router::new().route("/v1/messages", post(mock_claude));
                    axum::serve(listener, app).await.unwrap();
                })
        });
        port
    })
}

/// Fake Claude + director with a fake overlay connected. `tweak` adjusts the settings.
async fn setup(tweak: impl FnOnce(&mut Settings)) -> (Director, Ws, std::path::PathBuf) {
    let claude_port = fake_claude_port();
    std::env::set_var(
        "SD_CLAUDE_URL",
        format!("http://127.0.0.1:{claude_port}/v1/messages"),
    );
    std::env::set_var("SD_SECRET_ANTHROPIC_API_KEY", "test-key");
    std::env::set_var("SD_SECRET_ANAM_API_KEY", "test-anam");

    // Settings: real avatar mode, nothing else connected.
    let dir = std::env::temp_dir().join(format!("sd-flow-{}", uuid::Uuid::new_v4()));
    let path = dir.join("settings.json");
    let mut s = Settings::default();
    s.dry_run = false;
    s.server_port = free_port();
    s.summary_every_minutes = 0;
    s.active_preset = "gaming".into();
    for p in &mut s.presets {
        p.look_at = LookTarget::ObsProgram;
        p.max_gap_secs = 0.0; // no filler lines during the test
    }
    s.obs.port = free_port(); // nothing listens there
    tweak(&mut s);
    s.save(&path).unwrap();

    let d = Director::new(path);
    tokio::spawn(director_core::server::serve(d.clone()));
    let key = d.settings().overlay_key;
    let port = d.settings().server_port;
    for _ in 0..50 {
        if reqwest::get(format!("http://127.0.0.1:{port}/health"))
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?k={key}"))
        .await
        .unwrap();
    send(&mut ws, serde_json::json!({"type": "hello"})).await;
    (d, ws, dir)
}

/// Waits for a specific overlay command, ignoring others.
async fn expect(ws: &mut Ws, kind: &str, within: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let c = next_cmd(ws, left)
            .await
            .unwrap_or_else(|| panic!("timed out waiting for {kind}"));
        if c["type"] == kind {
            return c;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seamless_handover_and_fallback() {
    // 20-second sessions: next session prepared 8 s before the limit.
    let (d, mut ws, dir) = setup(|s| {
        s.max_session_seconds = 20;
        s.handover_mode = director_core::config::HandoverMode::Seamless;
    })
    .await;
    d.start().unwrap();
    expect(&mut ws, "start_session", Duration::from_secs(3)).await;
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;

    // ~12 s in: the next session is prepared in the background.
    let prep = expect(&mut ws, "prepare_handover", Duration::from_secs(16)).await;
    assert_eq!(prep["mic"], false);

    // He is mid-sentence when the new session becomes ready: no swap until he finishes.
    d.say("Hello".into());
    let (id, _) = read_line(&mut ws).await;
    send(&mut ws, serde_json::json!({"type": "handover_ready"})).await;
    assert!(
        next_cmd(&mut ws, Duration::from_millis(900))
            .await
            .is_none(),
        "must not swap mid-sentence"
    );
    send(
        &mut ws,
        serde_json::json!({"type": "speech_done", "id": id}),
    )
    .await;
    expect(&mut ws, "commit_handover", Duration::from_secs(2)).await;
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;

    // Next cycle: the plan refuses a second session -> quick restart between sentences instead.
    expect(&mut ws, "prepare_handover", Duration::from_secs(16)).await;
    send(&mut ws, serde_json::json!({"type": "handover_failed", "reason": "session token failed (429): too many concurrent sessions"})).await;
    expect(&mut ws, "start_session", Duration::from_secs(8)).await;
    assert_eq!(d.status().handover, "quick restart");

    d.stop();
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_flow_with_fake_claude_and_overlay() {
    let (d, mut ws, dir) = setup(|_| {}).await;
    let port = d.settings().server_port;

    // Wrong key is refused.
    assert!(
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?k=nope"))
            .await
            .is_err()
    );

    d.start().unwrap();
    let cmd = next_cmd(&mut ws, Duration::from_secs(3))
        .await
        .expect("start_session");
    assert_eq!(cmd["type"], "start_session");
    assert_eq!(cmd["mic"], false);

    // 0) Nothing is spoken while the avatar is still starting.
    d.say("Welcome everyone".into());
    assert!(
        next_cmd(&mut ws, Duration::from_millis(1200))
            .await
            .is_none(),
        "must wait for the avatar to be live"
    );
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;

    // 1) Once live, the waiting line streams to the overlay, cleaned of markdown.
    let (id, text) = read_line(&mut ws).await;
    assert_eq!(text, "Hello chat, nice to see you!");

    // While the avatar is still speaking, nothing new starts.
    d.say("Second line".into());
    assert!(
        next_cmd(&mut ws, Duration::from_millis(800))
            .await
            .is_none(),
        "must not talk over itself"
    );

    // Overlay reports speech finished -> the queued line goes out.
    send(
        &mut ws,
        serde_json::json!({"type": "speech_done", "id": id}),
    )
    .await;
    let (id2, _) = read_line(&mut ws).await;
    send(
        &mut ws,
        serde_json::json!({"type": "speech_done", "id": id2}),
    )
    .await;

    // 2) "[SKIP]" replies say nothing.
    d.say("SKIPTEST".into());
    assert!(
        next_cmd(&mut ws, Duration::from_millis(1500))
            .await
            .is_none(),
        "skip must stay silent"
    );

    // 3) Session ending is restarted automatically.
    send(
        &mut ws,
        serde_json::json!({"type": "session_ended", "reason": "test"}),
    )
    .await;
    let cmd = next_cmd(&mut ws, Duration::from_secs(4))
        .await
        .expect("restart");
    assert_eq!(cmd["type"], "start_session");

    // 4) Stop tells the overlay to end the session.
    d.stop();
    let mut saw_stop = false;
    while let Some(c) = next_cmd(&mut ws, Duration::from_secs(2)).await {
        if c["type"] == "stop_session" {
            saw_stop = true;
            break;
        }
    }
    assert!(saw_stop);
    assert!(!d.is_running());
    std::fs::remove_dir_all(dir).ok();
}

/// Waits for the next binary message (co-host mic sound) from the app.
async fn next_audio(ws: &mut Ws, within: Duration) -> Option<Vec<u8>> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(Message::Binary(b)))) => return Some(b.to_vec()),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

/// Counts mic chunks that arrive within `window`, ignoring commands.
async fn count_audio(ws: &mut Ws, window: Duration) -> usize {
    let deadline = tokio::time::Instant::now() + window;
    let mut n = 0;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return n;
        }
        match tokio::time::timeout(left, ws.next()).await {
            Ok(Some(Ok(Message::Binary(_)))) => n += 1,
            Ok(Some(Ok(_))) => continue,
            _ => return n,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn co_host_mic_reaches_the_overlay_and_pauses_while_the_host_talks() {
    // Development builds can use a test tone instead of a real microphone.
    std::env::set_var("SD_FAKE_MIC", "1");
    let (d, mut ws, dir) = setup(|s| {
        s.mic_mode = true;
        s.mic_device = "Some mic that isn't plugged in".into(); // the test mic is used regardless
    })
    .await;
    let mut ui = d.subscribe();
    assert_eq!(d.list_mics().unwrap()[0].name, "Test microphone (tone)");

    d.start().unwrap();
    let start = expect(&mut ws, "start_session", Duration::from_secs(3)).await;
    assert_eq!(start["mic"], true);

    // Sound arrives as 40 ms chunks of 16 kHz mono 16-bit PCM, about 25 a second.
    let chunk = next_audio(&mut ws, Duration::from_secs(3))
        .await
        .expect("mic audio");
    assert_eq!(chunk.len(), 640 * 2); // 16 kHz x 40 ms = 640 samples, 2 bytes each
    let n = count_audio(&mut ws, Duration::from_secs(1)).await;
    assert!((18..=32).contains(&n), "{n} chunks in a second");

    // The control panel gets level updates for the mic meter.
    let mut saw_level = false;
    while let Ok(ev) = ui.try_recv() {
        if let director_core::events::UiEvent::MicLevel {
            level,
            device,
            test,
            ..
        } = ev
        {
            assert!(!test && device == "Test microphone (tone)");
            saw_level |= level > 0.5;
        }
    }
    assert!(saw_level, "mic level events");

    // Pause option off (default): the mic keeps flowing while the host talks.
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;
    d.say("Hello".into());
    let (id, _) = read_line(&mut ws).await;
    assert!(
        count_audio(&mut ws, Duration::from_millis(600)).await >= 8,
        "mic must not pause by default"
    );
    send(
        &mut ws,
        serde_json::json!({"type": "speech_done", "id": id}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1200)).await;

    // Pause option on: nothing goes out while the host talks, and it resumes afterwards.
    let mut s = d.settings();
    s.mic_pause_while_host_talks = true;
    d.save_settings(s).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    d.say("Hello again".into());
    let (id, _) = read_line(&mut ws).await;
    tokio::time::sleep(Duration::from_millis(400)).await; // the engine notices on its next tick
    while next_audio(&mut ws, Duration::from_millis(50))
        .await
        .is_some()
    {} // drain what was in flight
    assert_eq!(
        count_audio(&mut ws, Duration::from_millis(700)).await,
        0,
        "mic must pause while the host talks"
    );
    send(
        &mut ws,
        serde_json::json!({"type": "speech_done", "id": id}),
    )
    .await;
    assert!(
        count_audio(&mut ws, Duration::from_millis(1500)).await >= 10,
        "mic must resume after the host finishes"
    );

    // Turning co-host mode off stops the sound.
    let mut s = d.settings();
    s.mic_mode = false;
    d.save_settings(s).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    while next_audio(&mut ws, Duration::from_millis(50))
        .await
        .is_some()
    {}
    assert_eq!(
        count_audio(&mut ws, Duration::from_millis(500)).await,
        0,
        "mic off"
    );

    d.stop();
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_with_nothing_to_say_backs_off_and_says_so() {
    // Fillers every 2 s after 1 s of silence, but Claude always answers [SKIP].
    let (d, mut ws, dir) = setup(|s| {
        s.host_prompt = "ALWAYSSKIP".into();
        for p in &mut s.presets {
            p.min_gap_secs = 1.0;
            p.max_gap_secs = 2.0;
        }
    })
    .await;
    let mut ui = d.subscribe();
    d.start().unwrap();
    expect(&mut ws, "start_session", Duration::from_secs(3)).await;
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    let n = ALWAYS_SKIP_REQUESTS.load(std::sync::atomic::Ordering::SeqCst);
    // A few quick tries, then a pause: not a request every second.
    assert!((2..=5).contains(&n), "{n} requests in 9 s");
    let mut notes = 0;
    while let Ok(ev) = ui.try_recv() {
        if let director_core::events::UiEvent::Log { text, .. } = ev {
            notes += text.contains("nothing to fill the silence") as usize;
        }
    }
    assert_eq!(notes, n, "every skip is shown in the log");
    // Nothing was sent to the avatar.
    assert!(next_cmd(&mut ws, Duration::from_millis(200))
        .await
        .is_none());
    d.stop();
    std::fs::remove_dir_all(dir).ok();
}

/// A chat message from "Ivan_BG1987": Claude never sees the numbers, and if the host says the full
/// username anyway, the avatar still only gets "Ivan".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usernames_are_spoken_without_numbers() {
    use axum::extract::Query;
    use axum::routing::get;
    use axum::Json;
    use serde_json::json;
    use std::collections::HashMap;

    let messages = |Query(q): Query<HashMap<String, String>>| async move {
        // The first page is history the app skips; the message comes after it.
        let items = if q.get("pageToken").map(String::as_str) == Some("p1") {
            json!([{"snippet": {"displayMessage": "@xX_Sl4yer_Xx is this a new camera?"},
                    "authorDetails": {"displayName": "@Ivan_BG1987"}}])
        } else {
            json!([])
        };
        let next = if q.contains_key("pageToken") {
            "p2"
        } else {
            "p1"
        };
        Json(json!({"items": items, "nextPageToken": next, "pollingIntervalMillis": 1}))
    };
    let videos = || async {
        Json(
            json!({"items": [{"id": "livestream1", "snippet": {"liveBroadcastContent": "live"},
            "liveStreamingDetails": {"activeLiveChatId": "chat-1"}}]}),
        )
    };
    let app = Router::new()
        .route("/videos", get(videos))
        .route("/liveChat/messages", get(messages));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::env::set_var("SD_YOUTUBE_API", format!("http://127.0.0.1:{port}"));
    std::env::set_var("SD_YOUTUBE_POLL_MS", "100");
    std::env::set_var("SD_SECRET_YOUTUBE_API_KEY", "test-key");

    let (d, mut ws, dir) = setup(|s| {
        s.host_prompt = "NAMETEST".into();
        s.active_preset = "just_chatting".into();
        s.youtube_video = "livestream1".into();
        s.chat_youtube = true;
    })
    .await;
    let mut ui = d.subscribe();
    d.start().unwrap();
    expect(&mut ws, "start_session", Duration::from_secs(3)).await;
    send(&mut ws, serde_json::json!({"type": "session_started"})).await;

    let start = expect(&mut ws, "say_start", Duration::from_secs(15)).await;
    let mut said = String::new();
    loop {
        let c = next_cmd(&mut ws, Duration::from_secs(5)).await.unwrap();
        match c["type"].as_str().unwrap() {
            "say_chunk" => said.push_str(c["text"].as_str().unwrap()),
            "say_end" => break,
            _ => {}
        }
    }
    assert!(start["id"].is_string());
    assert_eq!(said, "Good point, Ivan! Thanks, Ivan");

    let requests = NAME_REQUESTS.lock().unwrap().join("\n");
    assert!(
        requests.contains("- Ivan (YouTube): Slayer is this a new camera?"),
        "{requests}"
    );
    assert!(!requests.contains("1987") && !requests.contains("Sl4yer"));

    // The app window still shows who really wrote it.
    let mut full_name_in_app = false;
    while let Ok(ev) = ui.try_recv() {
        full_name_in_app |= serde_json::to_string(&ev).unwrap().contains("Ivan_BG1987");
    }
    assert!(full_name_in_app);

    d.stop();
    std::fs::remove_dir_all(dir).ok();
}
