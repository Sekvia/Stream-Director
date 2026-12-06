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

async fn mock_claude(body: String) -> ([(axum::http::HeaderName, &'static str); 1], String) {
    let reply = if body.contains("SKIPTEST") {
        sse(&["[SK", "IP]"])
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
