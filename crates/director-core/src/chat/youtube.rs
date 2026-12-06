//! YouTube live chat via the YouTube Data API v3 (needs an API key and the live video's ID or URL).

use super::{IncomingChat, Logger};
use crate::events::{LogLevel, Platform};
use anyhow::{anyhow, Context};
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;

const API: &str = "https://www.googleapis.com/youtube/v3";

pub fn spawn(
    video: String,
    api_key: String,
    tx: mpsc::Sender<IncomingChat>,
    log: Logger,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let http = reqwest::Client::new();
        let Some(video_id) = video_id_from(&video) else {
            log(
                LogLevel::Error,
                format!("YouTube: could not find a video ID in \"{video}\""),
            );
            return;
        };
        loop {
            match run(&http, &video_id, &api_key, &tx, &log).await {
                Ok(()) => return,
                Err(e) => log(
                    LogLevel::Warn,
                    format!("YouTube chat: {e}. Retrying in 30s"),
                ),
            }
            if tx.is_closed() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    })
}

async fn get_json(
    http: &reqwest::Client,
    url: &str,
    query: &[(&str, &str)],
) -> anyhow::Result<Value> {
    let resp = http.get(url).query(query).send().await?;
    let status = resp.status();
    let v: Value = resp.json().await.context("bad response from YouTube")?;
    if !status.is_success() {
        return Err(anyhow!(
            "{} ({status})",
            v["error"]["message"]
                .as_str()
                .unwrap_or("YouTube API error")
        ));
    }
    Ok(v)
}

async fn run(
    http: &reqwest::Client,
    video_id: &str,
    key: &str,
    tx: &mpsc::Sender<IncomingChat>,
    log: &Logger,
) -> anyhow::Result<()> {
    let v = get_json(
        http,
        &format!("{API}/videos"),
        &[
            ("part", "liveStreamingDetails"),
            ("id", video_id),
            ("key", key),
        ],
    )
    .await?;
    let chat_id = v["items"][0]["liveStreamingDetails"]["activeLiveChatId"]
        .as_str()
        .ok_or_else(|| anyhow!("video {video_id} has no active live chat (is the stream live?)"))?
        .to_string();
    log(LogLevel::Info, "YouTube chat connected".into());

    let mut page: Option<String> = None;
    let mut first = true;
    loop {
        let mut q = vec![
            ("liveChatId", chat_id.as_str()),
            ("part", "snippet,authorDetails"),
            ("maxResults", "200"),
            ("key", key),
        ];
        if let Some(p) = page.as_deref() {
            q.push(("pageToken", p));
        }
        let v = get_json(http, &format!("{API}/liveChat/messages"), &q).await?;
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
            log(LogLevel::Info, "YouTube stream ended; chat stopped".into());
            return Ok(());
        }
        page = v["nextPageToken"].as_str().map(str::to_string);
        // Respect YouTube's requested interval, but don't poll faster than every 5s (API quota).
        let wait = v["pollingIntervalMillis"]
            .as_u64()
            .unwrap_or(5000)
            .max(5000);
        tokio::time::sleep(Duration::from_millis(wait)).await;
    }
}

/// Accepts a bare ID or any common YouTube URL form.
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

#[cfg(test)]
mod tests {
    use super::video_id_from;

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
        assert_eq!(
            video_id_from("https://www.youtube.com/live/dQw4w9WgXcQ?si=x").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(video_id_from("nope"), None);
    }
}
