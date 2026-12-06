//! YouTube chat against a fake YouTube API: find the channel, wait while it's not live, pick up the stream
//! when it goes live, skip old chat history, read new messages, and go back to waiting when the stream ends.

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use director_core::chat::youtube;
use director_core::events::{LogLevel, Platform};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Fake {
    videos_calls: AtomicUsize,
    chat_calls: AtomicUsize,
    search_calls: AtomicUsize,
    keys_seen: Mutex<Vec<String>>,
}

type Q = Query<HashMap<String, String>>;

async fn channels(State(f): State<Arc<Fake>>, Query(q): Q) -> Json<Value> {
    f.keys_seen
        .lock()
        .unwrap()
        .push(q.get("key").cloned().unwrap_or_default());
    assert_eq!(
        q.get("forHandle").map(String::as_str),
        Some("@crazychannel")
    );
    Json(
        json!({"items": [{"id": "UCabcdefghijklmnopqrstuv", "snippet": {"title": "Crazy Channel"},
        "contentDetails": {"relatedPlaylists": {"uploads": "UUabcdefghijklmnopqrstuv"}}}]}),
    )
}

async fn playlist_items(Query(q): Q) -> Json<Value> {
    assert_eq!(
        q.get("playlistId").map(String::as_str),
        Some("UUabcdefghijklmnopqrstuv")
    );
    Json(
        json!({"items": [{"contentDetails": {"videoId": "oldvideo001"}}, {"contentDetails": {"videoId": "livestream1"}}]}),
    )
}

async fn videos(State(f): State<Arc<Fake>>) -> Json<Value> {
    // Not live for the first 3 checks, then live.
    let n = f.videos_calls.fetch_add(1, Ordering::SeqCst);
    let live = n >= 3;
    Json(json!({"items": [
        {"id": "oldvideo001", "snippet": {"liveBroadcastContent": "none"}, "liveStreamingDetails": {"actualEndTime": "2026-01-01T00:00:00Z"}},
        {"id": "livestream1", "snippet": {"liveBroadcastContent": if live { "live" } else { "upcoming" }},
         "liveStreamingDetails": {"activeLiveChatId": "chat-1"}}
    ]}))
}

async fn search(State(f): State<Arc<Fake>>) -> Json<Value> {
    f.search_calls.fetch_add(1, Ordering::SeqCst);
    Json(json!({"items": []}))
}

async fn messages(State(f): State<Arc<Fake>>, Query(q): Q) -> Json<Value> {
    assert_eq!(q.get("liveChatId").map(String::as_str), Some("chat-1"));
    let n = f.chat_calls.fetch_add(1, Ordering::SeqCst);
    let msg = |author: &str, text: &str| json!({"snippet": {"displayMessage": text}, "authorDetails": {"displayName": author}});
    Json(match n {
        0 => {
            json!({"items": [msg("Earlier", "old message before we connected")], "nextPageToken": "p1", "pollingIntervalMillis": 1})
        }
        1 => {
            json!({"items": [msg("Viewer1", "hello from youtube"), msg("Viewer2", "what are you editing?")], "nextPageToken": "p2"})
        }
        2 => json!({"items": [], "nextPageToken": "p3"}),
        _ => json!({"items": [], "offlineAt": "2026-12-06T12:00:00Z"}),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finds_the_live_stream_from_the_channel_and_reads_chat() {
    let fake = Arc::new(Fake::default());
    let app = Router::new()
        .route("/channels", get(channels))
        .route("/playlistItems", get(playlist_items))
        .route("/videos", get(videos))
        .route("/search", get(search))
        .route("/liveChat/messages", get(messages))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::env::set_var("SD_YOUTUBE_API", format!("http://127.0.0.1:{port}"));
    std::env::set_var("SD_YOUTUBE_POLL_MS", "100");

    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let logs2 = logs.clone();
    let log: director_core::chat::Logger =
        Arc::new(move |_lvl: LogLevel, t: String| logs2.lock().unwrap().push(t));
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let task = youtube::spawn(
        "https://www.youtube.com/@crazychannel".into(),
        "test-key".into(),
        tx,
        log,
    );

    let first = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("no chat")
        .unwrap();
    let second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("no chat")
        .unwrap();
    assert_eq!(
        (first.platform, first.author.as_str(), first.text.as_str()),
        (Platform::Youtube, "Viewer1", "hello from youtube")
    );
    assert_eq!(second.author, "Viewer2");

    // Stream ends -> back to waiting, no crash, and the old message was never delivered.
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        rx.try_recv().is_err(),
        "history or extra messages delivered"
    );
    let logs = logs.lock().unwrap().join("\n");
    println!("{logs}");
    assert!(logs.contains("YouTube channel: Crazy Channel"));
    assert!(logs.contains("not live yet"));
    assert!(logs.contains("YouTube chat connected (stream livestream1)"));
    assert!(logs.contains("YouTube stream ended; waiting for the next one"));
    assert!(logs.contains("every 10s: about 1800 quota units an hour"));
    // The expensive search backup ran only once while waiting (it's rate-limited).
    assert_eq!(fake.search_calls.load(Ordering::SeqCst), 1);
    assert!(fake
        .keys_seen
        .lock()
        .unwrap()
        .iter()
        .all(|k| k == "test-key"));
    task.abort();
}
