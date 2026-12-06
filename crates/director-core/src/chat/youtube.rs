//! YouTube live chat via the YouTube Data API v3.
//!
//! Enter your channel once (`@handle`, channel URL or channel ID): when the director starts, this finds your
//! current live stream, waits for it if you're not live yet, and follows you to the next stream when one ends.
//! A specific live video URL or ID also works.
//!
//! Quota: the free daily quota is 10,000 units. Reading chat costs 5 units per check, so chat is checked every
//! 10 seconds (about 1,800 units an hour, roughly 5.5 hours of streaming a day). Finding the live stream costs
//! 2 units per check via the channel's uploads, with YouTube's live search (its own small daily allowance) as backup.

use super::{IncomingChat, Logger};
use crate::events::{LogLevel, Platform};
use anyhow::{anyhow, Context};
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const API: &str = "https://www.googleapis.com/youtube/v3";
/// Seconds between chat checks (YouTube may ask for longer).
pub const CHAT_POLL_SECS: u64 = 10;
/// Seconds between "are you live yet?" checks; after a while of not being live, checks slow down.
const WAIT_POLL_SECS: u64 = 30;
const WAIT_POLL_SLOW_SECS: u64 = 120;
const SLOW_DOWN_AFTER_SECS: u64 = 600;
/// Minimum seconds between live-search fallbacks (search has a separate allowance of ~100 calls a day).
const SEARCH_EVERY_SECS: u64 = 180;

fn api_base() -> String {
    // Development builds only: point at a fake YouTube API for automated tests.
    if cfg!(debug_assertions) {
        if let Ok(url) = std::env::var("SD_YOUTUBE_API") {
            return url;
        }
    }
    API.to_string()
}

fn poll_ms(default_secs: u64) -> u64 {
    // Development builds only: faster polling for automated tests.
    if cfg!(debug_assertions) {
        if let Some(s) = std::env::var("SD_YOUTUBE_POLL_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            return s.max(1);
        }
    }
    default_secs * 1000
}

/// What the user typed in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Video(String),
    Handle(String),
    ChannelId(String),
}

/// Accepts `@handle`, channel URLs (`/@handle`, `/channel/UC…`), channel IDs, or a live video URL/ID.
pub fn parse_target(input: &str) -> Option<Target> {
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    let is_id_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let is_channel_id =
        |id: &str| id.len() == 24 && id.starts_with("UC") && id.chars().all(is_id_char);

    // Channel URLs first: youtube.com/@name (also /@name/live, /@name/streams) and /channel/UC…
    if let Some(rest) = s.split("/@").nth(1) {
        let handle: String = rest
            .chars()
            .take_while(|c| *c != '/' && *c != '?')
            .collect();
        if !handle.is_empty() {
            return Some(Target::Handle(handle));
        }
    }
    if let Some(rest) = s.split("/channel/").nth(1) {
        let id: String = rest.chars().take_while(|c| is_id_char(*c)).collect();
        if is_channel_id(&id) {
            return Some(Target::ChannelId(id));
        }
    }
    if let Some(handle) = s.strip_prefix('@') {
        return Some(Target::Handle(handle.to_string()));
    }
    if is_channel_id(s) {
        return Some(Target::ChannelId(s.to_string()));
    }
    if let Some(id) = video_id_from(s) {
        return Some(Target::Video(id));
    }
    // A bare name without "@" is taken as a handle.
    if !s.contains('/') && !s.contains(' ') {
        return Some(Target::Handle(s.to_string()));
    }
    None
}

/// Accepts a bare video ID or any common YouTube video URL form.
pub fn video_id_from(input: &str) -> Option<String> {
    let s = input.trim();
    let valid = |id: &str| {
        id.len() == 11
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if valid(s) {
        return Some(s.to_string());
    }
    let candidates = [
        s.split("v=").nth(1),
        s.split("youtu.be/").nth(1),
        s.split("/live/").nth(1),
        s.split("/shorts/").nth(1),
    ];
    candidates
        .into_iter()
        .flatten()
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
        })
        .find(|id| valid(id))
}

pub fn spawn(
    input: String,
    api_key: String,
    tx: mpsc::Sender<IncomingChat>,
    log: Logger,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Some(target) = parse_target(&input) else {
            log(
                LogLevel::Error,
                format!("YouTube: \"{input}\" isn't a channel (@handle) or a live video"),
            );
            return;
        };
        let yt = Yt {
            http: reqwest::Client::new(),
            key: api_key,
            base: api_base(),
        };
        let units_per_hour = 3600 / CHAT_POLL_SECS * 5;
        log(
            LogLevel::Info,
            format!(
                "YouTube chat is checked every {CHAT_POLL_SECS}s: about {units_per_hour} quota units an hour, so the free daily quota covers about {:.1} hours of streaming",
                10_000.0 / units_per_hour as f64
            ),
        );
        let mut finder = match &target {
            Target::Video(_) => None,
            _ => match yt.channel(&target).await {
                Ok(ch) => {
                    log(LogLevel::Info, format!("YouTube channel: {}", ch.title));
                    Some(LiveFinder::new(ch))
                }
                Err(e) => {
                    log(LogLevel::Error, format!("YouTube: {e:#}"));
                    return;
                }
            },
        };

        let mut waiting_logged = false;
        let mut waiting_since = Instant::now();
        loop {
            if tx.is_closed() {
                return;
            }
            // Which live chat to read?
            let live = match (&target, finder.as_mut()) {
                (Target::Video(id), _) => yt
                    .live_chat_of(id)
                    .await
                    .map(|c| c.map(|c| (id.clone(), c))),
                (_, Some(f)) => f.find(&yt).await,
                _ => Ok(None),
            };
            match live {
                Ok(Some((video, chat_id))) => {
                    waiting_logged = false;
                    waiting_since = Instant::now();
                    log(
                        LogLevel::Info,
                        format!("YouTube chat connected (stream {video})"),
                    );
                    match read_chat(&yt, &chat_id, &tx).await {
                        Ok(()) => log(
                            LogLevel::Info,
                            "YouTube stream ended; waiting for the next one".into(),
                        ),
                        Err(e) => log(LogLevel::Warn, format!("YouTube chat: {e:#}. Reconnecting")),
                    }
                    if tx.is_closed() {
                        return;
                    }
                }
                Ok(None) => {
                    if !waiting_logged {
                        waiting_logged = true;
                        log(LogLevel::Info, "YouTube: not live yet; the chat connects as soon as your stream starts".into());
                    }
                }
                Err(e) => log(LogLevel::Warn, format!("YouTube: {e:#}")),
            }
            let wait = if waiting_since.elapsed() >= Duration::from_secs(SLOW_DOWN_AFTER_SECS) {
                WAIT_POLL_SLOW_SECS
            } else {
                WAIT_POLL_SECS
            };
            tokio::time::sleep(Duration::from_millis(poll_ms(wait))).await;
        }
    })
}

struct Yt {
    http: reqwest::Client,
    key: String,
    base: String,
}

#[derive(Debug, Clone)]
struct Channel {
    id: String,
    uploads: String,
    title: String,
}

impl Yt {
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Value> {
        let mut q: Vec<(&str, &str)> = query.to_vec();
        q.push(("key", &self.key));
        let resp = self
            .http
            .get(format!("{}/{path}", self.base))
            .query(&q)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .context("could not reach YouTube")?;
        let status = resp.status();
        let v: Value = resp.json().await.context("bad response from YouTube")?;
        if !status.is_success() {
            let reason = v["error"]["errors"][0]["reason"]
                .as_str()
                .unwrap_or_default();
            let msg = v["error"]["message"]
                .as_str()
                .unwrap_or("YouTube API error");
            if reason == "quotaExceeded" {
                return Err(anyhow!(
                    "the YouTube API's daily quota is used up (it resets at midnight Pacific time)"
                ));
            }
            return Err(anyhow!("{msg} ({status}, {reason})"));
        }
        Ok(v)
    }

    async fn channel(&self, target: &Target) -> anyhow::Result<Channel> {
        let v = match target {
            Target::Handle(h) => {
                let handle = format!("@{}", h.trim_start_matches('@'));
                self.get(
                    "channels",
                    &[
                        ("part", "id,snippet,contentDetails"),
                        ("forHandle", &handle),
                    ],
                )
                .await?
            }
            Target::ChannelId(id) => {
                self.get(
                    "channels",
                    &[("part", "id,snippet,contentDetails"), ("id", id)],
                )
                .await?
            }
            Target::Video(_) => return Err(anyhow!("not a channel")),
        };
        let item = &v["items"][0];
        let id = item["id"].as_str().ok_or_else(|| match target {
            Target::Handle(h) => anyhow!("no YouTube channel found for @{h}"),
            _ => anyhow!("no YouTube channel found"),
        })?;
        Ok(Channel {
            id: id.to_string(),
            uploads: item["contentDetails"]["relatedPlaylists"]["uploads"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            title: item["snippet"]["title"].as_str().unwrap_or(id).to_string(),
        })
    }

    /// The live chat ID of a video, if it is live right now.
    async fn live_chat_of(&self, video: &str) -> anyhow::Result<Option<String>> {
        let v = self
            .get(
                "videos",
                &[("part", "snippet,liveStreamingDetails"), ("id", video)],
            )
            .await?;
        Ok(live_chat_from_items(&v).map(|(_, chat)| chat))
    }
}

/// Picks the first video that is live now and has an active chat: (video ID, live chat ID).
fn live_chat_from_items(v: &Value) -> Option<(String, String)> {
    v["items"].as_array()?.iter().find_map(|item| {
        let live = item["snippet"]["liveBroadcastContent"].as_str() == Some("live");
        let chat = item["liveStreamingDetails"]["activeLiveChatId"].as_str()?;
        let id = item["id"].as_str()?;
        (live && item["liveStreamingDetails"]["actualEndTime"].is_null())
            .then(|| (id.to_string(), chat.to_string()))
    })
}

struct LiveFinder {
    channel: Channel,
    last_search: Option<Instant>,
}

impl LiveFinder {
    fn new(channel: Channel) -> Self {
        Self {
            channel,
            last_search: None,
        }
    }

    /// Finds the channel's current live stream: (video ID, live chat ID).
    async fn find(&mut self, yt: &Yt) -> anyhow::Result<Option<(String, String)>> {
        // 1) Newest uploads (live streams are listed there): 2 units.
        if !self.channel.uploads.is_empty() {
            let items = yt
                .get(
                    "playlistItems",
                    &[
                        ("part", "contentDetails"),
                        ("playlistId", &self.channel.uploads),
                        ("maxResults", "5"),
                    ],
                )
                .await?;
            let ids: Vec<&str> = items["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i["contentDetails"]["videoId"].as_str())
                .collect();
            if !ids.is_empty() {
                let videos = yt
                    .get(
                        "videos",
                        &[
                            ("part", "snippet,liveStreamingDetails"),
                            ("id", &ids.join(",")),
                        ],
                    )
                    .await?;
                if let Some(found) = live_chat_from_items(&videos) {
                    return Ok(Some(found));
                }
            }
        }
        // 2) Backup: YouTube's live search, at most every few minutes.
        if self
            .last_search
            .map(|t| t.elapsed() >= Duration::from_secs(SEARCH_EVERY_SECS))
            .unwrap_or(true)
        {
            self.last_search = Some(Instant::now());
            let found = yt
                .get(
                    "search",
                    &[
                        ("part", "id"),
                        ("channelId", &self.channel.id),
                        ("eventType", "live"),
                        ("type", "video"),
                    ],
                )
                .await?;
            if let Some(video) = found["items"][0]["id"]["videoId"].as_str() {
                if let Some(chat) = yt.live_chat_of(video).await? {
                    return Ok(Some((video.to_string(), chat)));
                }
            }
        }
        Ok(None)
    }
}

/// Reads chat until the stream ends (Ok) or something fails (Err).
async fn read_chat(yt: &Yt, chat_id: &str, tx: &mpsc::Sender<IncomingChat>) -> anyhow::Result<()> {
    let mut page: Option<String> = None;
    let mut first = true;
    loop {
        let mut q = vec![
            ("liveChatId", chat_id),
            ("part", "snippet,authorDetails"),
            ("maxResults", "200"),
        ];
        if let Some(p) = page.as_deref() {
            q.push(("pageToken", p));
        }
        let v = match yt.get("liveChat/messages", &q).await {
            Ok(v) => v,
            // The chat closes when the stream ends.
            Err(e) if e.to_string().contains("liveChatEnded") => return Ok(()),
            Err(e) => return Err(e),
        };
        // The first page is old history: skip it so the host doesn't answer stale messages.
        if !first {
            for item in v["items"].as_array().into_iter().flatten() {
                let text = item["snippet"]["displayMessage"]
                    .as_str()
                    .unwrap_or_default();
                let author = item["authorDetails"]["displayName"]
                    .as_str()
                    .unwrap_or("viewer");
                if text.is_empty() {
                    continue;
                }
                let m = IncomingChat {
                    platform: Platform::Youtube,
                    author: author.into(),
                    text: text.into(),
                };
                if tx.send(m).await.is_err() {
                    return Ok(());
                }
            }
        }
        first = false;
        if v["offlineAt"].is_string() {
            return Ok(());
        }
        page = v["nextPageToken"].as_str().map(str::to_string);
        let asked = v["pollingIntervalMillis"].as_u64().unwrap_or(0);
        let wait = if cfg!(debug_assertions) && std::env::var("SD_YOUTUBE_POLL_MS").is_ok() {
            poll_ms(CHAT_POLL_SECS)
        } else {
            asked.max(CHAT_POLL_SECS * 1000)
        };
        tokio::time::sleep(Duration::from_millis(wait)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        use Target::*;
        let h = |s: &str| Some(Handle(s.into()));
        assert_eq!(parse_target("@CrazyChannel"), h("CrazyChannel"));
        assert_eq!(
            parse_target("https://www.youtube.com/@CrazyChannel"),
            h("CrazyChannel")
        );
        assert_eq!(
            parse_target("https://www.youtube.com/@CrazyChannel/live"),
            h("CrazyChannel")
        );
        assert_eq!(
            parse_target("youtube.com/@my.name/streams?x=1"),
            h("my.name")
        );
        assert_eq!(
            parse_target("UCabcdefghijklmnopqrstuv"),
            Some(ChannelId("UCabcdefghijklmnopqrstuv".into()))
        );
        assert_eq!(
            parse_target("https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv"),
            Some(ChannelId("UCabcdefghijklmnopqrstuv".into()))
        );
        assert_eq!(
            parse_target("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            Some(Video("dQw4w9WgXcQ".into()))
        );
        assert_eq!(
            parse_target("https://www.youtube.com/live/dQw4w9WgXcQ?si=x"),
            Some(Video("dQw4w9WgXcQ".into()))
        );
        assert_eq!(
            parse_target("dQw4w9WgXcQ"),
            Some(Video("dQw4w9WgXcQ".into()))
        );
        assert_eq!(parse_target("mychannel"), h("mychannel"));
        assert_eq!(parse_target("  "), None);
    }

    #[test]
    fn video_ids() {
        assert_eq!(video_id_from("dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(
            video_id_from("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            video_id_from("https://youtu.be/dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(video_id_from("nope"), None);
    }

    #[test]
    fn picks_the_live_video() {
        let v = serde_json::json!({"items": [
            {"id": "upcoming001", "snippet": {"liveBroadcastContent": "upcoming"}, "liveStreamingDetails": {"activeLiveChatId": "c0"}},
            {"id": "ended000001", "snippet": {"liveBroadcastContent": "none"}, "liveStreamingDetails": {"actualEndTime": "x"}},
            {"id": "livenow0001", "snippet": {"liveBroadcastContent": "live"}, "liveStreamingDetails": {"activeLiveChatId": "chat1"}}
        ]});
        assert_eq!(
            live_chat_from_items(&v),
            Some(("livenow0001".into(), "chat1".into()))
        );
        assert_eq!(
            live_chat_from_items(&serde_json::json!({"items": []})),
            None
        );
    }
}
