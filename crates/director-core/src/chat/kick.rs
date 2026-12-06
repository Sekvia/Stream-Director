//! Kick chat, read anonymously over Kick's public Pusher WebSocket (no login needed to read).
//!
//! Kick has no official way for a desktop app to read chat live (its official API only delivers chat to a public
//! web server), so this uses the same public WebSocket that kick.com's own website uses. Kick can change the
//! WebSocket key without notice (it did in October 2026); when that happens the log says so, and the key can be
//! set in Settings until an app update ships the new one.

use super::{IncomingChat, Logger};
use crate::events::{LogLevel, Platform};
use anyhow::{anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Kick's current public Pusher app key and cluster (rotated by Kick on 2026-10-17).
pub const DEFAULT_KEY: &str = "34bf7a0ff419a2a775b9";
pub const DEFAULT_CLUSTER: &str = "us2";

pub struct KickConfig {
    /// Channel name (slug), e.g. "mychannel".
    pub channel: String,
    /// Chatroom ID if known (0 = look it up from the channel name).
    pub chatroom_id: u64,
    /// Pusher app key override (empty = the built-in key).
    pub key: String,
}

/// Called with (channel slug, chatroom ID) after a successful lookup, so it can be remembered.
pub type OnResolved = Box<dyn FnOnce(String, u64) + Send>;

pub fn spawn(
    cfg: KickConfig,
    tx: mpsc::Sender<IncomingChat>,
    log: Logger,
    on_resolved: OnResolved,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let slug = normalize_slug(&cfg.channel);
        let key = if cfg.key.trim().is_empty() {
            DEFAULT_KEY.to_string()
        } else {
            cfg.key.trim().to_string()
        };

        let chatroom = if cfg.chatroom_id > 0 {
            cfg.chatroom_id
        } else {
            match resolve_chatroom(&slug).await {
                Ok(id) => {
                    log(
                        LogLevel::Info,
                        format!("Kick: found chatroom {id} for \"{slug}\""),
                    );
                    on_resolved(slug.clone(), id);
                    id
                }
                Err(e) => {
                    log(
                        LogLevel::Error,
                        format!(
                            "Kick: couldn't look up the chatroom for \"{slug}\" ({e}). Open https://kick.com/api/v2/channels/{slug} \
                             in your browser, find \"chatroom\":{{\"id\": NUMBER and enter that number in Settings › Kick chatroom ID."
                        ),
                    );
                    return;
                }
            }
        };

        let mut backoff = 2;
        loop {
            match run(&key, chatroom, &slug, &tx, &log).await {
                Ok(()) => log(
                    LogLevel::Warn,
                    "Kick chat disconnected, reconnecting".into(),
                ),
                Err(e) => {
                    let text = e.to_string();
                    log(
                        LogLevel::Warn,
                        format!("Kick chat: {text}. Retrying in {backoff}s"),
                    );
                    if text.contains("key was rejected") {
                        backoff = 300; // retrying won't help until the key is updated
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(300);
        }
    })
}

/// "https://kick.com/Some_Name" or "Some_Name" -> "some-name" (Kick slugs use dashes).
pub fn normalize_slug(input: &str) -> String {
    let s = input.trim().trim_end_matches('/');
    let s = s.rsplit('/').next().unwrap_or(s);
    s.trim_start_matches('@').to_lowercase().replace('_', "-")
}

/// Kick's channel API sits behind Cloudflare, which refuses some kinds of connections and not others, and
/// differently on different systems. So try a few connection styles before giving up.
fn lookup_clients() -> Vec<reqwest::Client> {
    let app_ua = concat!(
        "StreamDirector/",
        env!("CARGO_PKG_VERSION"),
        " (+https://github.com/Sekvia/stream-director)"
    );
    let browser_ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
    let base = || reqwest::Client::builder().timeout(Duration::from_secs(15));
    [
        base().http1_only().user_agent(app_ua),
        base(),
        base().user_agent(app_ua),
        base().http1_only(),
        base().http1_only().user_agent(browser_ua),
    ]
    .into_iter()
    .filter_map(|b| b.build().ok())
    .collect()
}

async fn resolve_chatroom(slug: &str) -> anyhow::Result<u64> {
    if slug.is_empty() {
        bail!("no channel name");
    }
    let mut last = anyhow!("no response");
    let urls = [
        format!("https://kick.com/api/v2/channels/{slug}"),
        format!("https://kick.com/api/v1/channels/{slug}"),
    ];
    for http in lookup_clients() {
        for url in &urls {
            match http
                .get(url)
                .header("Accept", "application/json")
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let v: Value = resp.json().await.map_err(|_| {
                        anyhow!("Kick returned a page instead of data (Cloudflare check?)")
                    })?;
                    if let Some(id) = v["chatroom"]["id"].as_u64() {
                        return Ok(id);
                    }
                    last = anyhow!("no chatroom in Kick's answer");
                }
                Ok(resp) if resp.status().as_u16() == 404 => {
                    bail!("there is no Kick channel called \"{slug}\"")
                }
                Ok(resp) => last = anyhow!("Kick answered {}", resp.status()),
                Err(e) => last = anyhow!("{e}"),
            }
        }
    }
    Err(last)
}

async fn run(
    key: &str,
    chatroom: u64,
    slug: &str,
    tx: &mpsc::Sender<IncomingChat>,
    log: &Logger,
) -> anyhow::Result<()> {
    let url = format!("wss://ws-{DEFAULT_CLUSTER}.pusher.com/app/{key}?protocol=7&client=js&version=8.4.0&flash=false");
    let (ws, _) = tokio_tungstenite::connect_async(&url).await?;
    let (mut write, mut read) = ws.split();
    let channel = format!("chatrooms.{chatroom}.v2");
    let mut subscribed = false;

    // Pusher closes idle connections; the server pings us, and we ping it if it's quiet.
    let mut idle = tokio::time::interval(Duration::from_secs(60));
    idle.tick().await;
    loop {
        let msg = tokio::select! {
            m = read.next() => match m {
                Some(m) => m?,
                None => return Ok(()),
            },
            _ = idle.tick() => {
                write.send(Message::Text(json!({"event": "pusher:ping", "data": {}}).to_string().into())).await?;
                continue;
            }
        };
        let Message::Text(text) = msg else { continue };
        let Ok(frame) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match frame["event"].as_str().unwrap_or_default() {
            "pusher:connection_established" => {
                let sub =
                    json!({"event": "pusher:subscribe", "data": {"auth": "", "channel": channel}});
                write.send(Message::Text(sub.to_string().into())).await?;
            }
            "pusher_internal:subscription_succeeded" if !subscribed => {
                subscribed = true;
                log(LogLevel::Info, format!("Kick chat connected: {slug}"));
            }
            "pusher:ping" => {
                write
                    .send(Message::Text(
                        json!({"event": "pusher:pong", "data": {}})
                            .to_string()
                            .into(),
                    ))
                    .await?;
            }
            "pusher:error" => {
                let data = data_of(&frame);
                let code = data["code"].as_i64().unwrap_or_default();
                if code == 4001 || code == 4003 {
                    bail!("Kick's chat key was rejected (Kick probably changed it). Check for a Stream Director update, or set the new key in Settings");
                }
                bail!("{}", data["message"].as_str().unwrap_or("Pusher error"));
            }
            _ => {
                if let Some(m) = parse_chat_frame(&frame) {
                    if tx.send(m).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Pusher puts the payload in "data" as a JSON string (sometimes as an object).
fn data_of(frame: &Value) -> Value {
    match &frame["data"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        other => other.clone(),
    }
}

/// Turns a Kick chat frame into a chat message (None for anything else).
pub fn parse_chat_frame(frame: &Value) -> Option<IncomingChat> {
    let event = frame["event"].as_str()?;
    if !matches!(
        event,
        "App\\Events\\ChatMessageEvent" | "App\\Events\\ChatMessageSentEvent"
    ) {
        return None;
    }
    let data = data_of(frame);
    let author = data["sender"]["username"]
        .as_str()
        .or_else(|| data["sender"]["slug"].as_str())?
        .to_string();
    let content = data["content"].as_str()?;
    let text = clean_emotes(content);
    if text.trim().is_empty() {
        return None;
    }
    Some(IncomingChat {
        platform: Platform::Kick,
        author,
        text,
    })
}

/// "[emote:123:CaptFail] nice" -> ":CaptFail: nice"
pub fn clean_emotes(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find("[emote:") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        match after.find(']') {
            Some(end) => {
                let inner = &after[7..end]; // "123:Name"
                let name = inner.split_once(':').map(|(_, n)| n).unwrap_or(inner);
                out.push(':');
                out.push_str(name);
                out.push(':');
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(after);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chat_frames() {
        let data = json!({"id": "x", "chatroom_id": 715, "content": "is that [emote:5756614:CaptFail] real?",
            "type": "message", "sender": {"id": 1, "username": "VISIBLEKAIRO", "slug": "visiblekairo"}});
        let frame = json!({"event": "App\\Events\\ChatMessageEvent", "channel": "chatrooms.715.v2", "data": data.to_string()});
        let m = parse_chat_frame(&frame).unwrap();
        assert_eq!(m.platform, Platform::Kick);
        assert_eq!(m.author, "VISIBLEKAIRO");
        assert_eq!(m.text, "is that :CaptFail: real?");
        let other = json!({"event": "App\\Events\\UserBannedEvent", "data": "{}"});
        assert!(parse_chat_frame(&other).is_none());
    }

    #[test]
    fn slugs_and_emotes() {
        assert_eq!(normalize_slug("https://kick.com/Some_Name/"), "some-name");
        assert_eq!(normalize_slug(" @MyChannel "), "mychannel");
        assert_eq!(clean_emotes("[emote:1:A][emote:2:B]"), ":A::B:");
        assert_eq!(clean_emotes("broken [emote:1"), "broken [emote:1");
    }

    /// Reads a few messages from a live Kick channel. Needs the internet and a live channel:
    /// `KICK_LIVE_CHANNEL=somechannel cargo test -p director-core kick_live -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn kick_live() {
        let channel = std::env::var("KICK_LIVE_CHANNEL").unwrap_or_else(|_| "trainwreckstv".into());
        let (tx, mut rx) = mpsc::channel(32);
        let log: Logger = std::sync::Arc::new(|lvl, t| println!("[{lvl:?}] {t}"));
        let task = spawn(
            KickConfig {
                channel,
                chatroom_id: 0,
                key: String::new(),
            },
            tx,
            log,
            Box::new(|slug, id| println!("resolved {slug} -> {id}")),
        );
        for _ in 0..3 {
            let m = tokio::time::timeout(Duration::from_secs(60), rx.recv())
                .await
                .expect("no chat within 60s")
                .unwrap();
            println!("{}: {}", m.author, m.text);
        }
        task.abort();
    }
}
