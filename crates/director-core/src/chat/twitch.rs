//! Twitch chat, read anonymously over Twitch's IRC WebSocket (no login needed to read).

use super::{IncomingChat, Logger};
use crate::events::{LogLevel, Platform};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const URL: &str = "wss://irc-ws.chat.twitch.tv:443";

pub fn spawn(
    channel: String,
    tx: mpsc::Sender<IncomingChat>,
    log: Logger,
) -> tokio::task::JoinHandle<()> {
    let channel = channel.trim().trim_start_matches('#').to_lowercase();
    tokio::spawn(async move {
        let mut backoff = 2;
        loop {
            match run(&channel, &tx, &log).await {
                Ok(()) => log(
                    LogLevel::Warn,
                    "Twitch chat disconnected, reconnecting".into(),
                ),
                Err(e) => log(
                    LogLevel::Warn,
                    format!("Twitch chat: {e}. Retrying in {backoff}s"),
                ),
            }
            if tx.is_closed() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(60);
        }
    })
}

async fn run(channel: &str, tx: &mpsc::Sender<IncomingChat>, log: &Logger) -> anyhow::Result<()> {
    let (ws, _) = tokio_tungstenite::connect_async(URL).await?;
    let (mut write, mut read) = ws.split();
    let nick = format!("justinfan{}", rand::random_range(10000..99999));
    for line in [
        "CAP REQ :twitch.tv/tags".to_string(),
        "PASS SCHMOOPIIE".to_string(),
        format!("NICK {nick}"),
        format!("JOIN #{channel}"),
    ] {
        write.send(Message::Text(line.into())).await?;
    }
    log(LogLevel::Info, format!("Twitch chat connected: #{channel}"));
    while let Some(msg) = read.next().await {
        let Message::Text(text) = msg? else { continue };
        for line in text.lines() {
            if line.starts_with("PING") {
                write
                    .send(Message::Text(line.replacen("PING", "PONG", 1).into()))
                    .await?;
            } else if let Some(m) = parse_privmsg(line) {
                if tx.send(m).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

/// Parses "@tags :user!user@host PRIVMSG #chan :message".
pub fn parse_privmsg(line: &str) -> Option<IncomingChat> {
    let (tags, rest) = match line.strip_prefix('@') {
        Some(r) => r.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("PRIVMSG ")?;
    let (_chan, text) = rest.split_once(" :")?;
    let login = prefix.split('!').next().unwrap_or(prefix);
    let display = tags
        .split(';')
        .find_map(|t| t.strip_prefix("display-name="))
        .filter(|d| !d.is_empty())
        .unwrap_or(login);
    let text = text.trim_end_matches('\r');
    // "/me" actions arrive wrapped in \x01ACTION ...\x01
    let text = text
        .strip_prefix("\u{1}ACTION ")
        .and_then(|t| t.strip_suffix('\u{1}'))
        .unwrap_or(text);
    Some(IncomingChat {
        platform: Platform::Twitch,
        author: display.to_string(),
        text: text.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tagged_privmsg() {
        let line = "@badge-info=;color=#FF0000;display-name=Ivan_BG;emotes= :ivan_bg!ivan_bg@ivan_bg.tmi.twitch.tv PRIVMSG #crazy :is that Sofia?";
        let m = parse_privmsg(line).unwrap();
        assert_eq!(m.author, "Ivan_BG");
        assert_eq!(m.text, "is that Sofia?");
        assert!(parse_privmsg(":tmi.twitch.tv 001 justinfan1 :Welcome").is_none());
    }

    #[test]
    fn parses_action() {
        let m = parse_privmsg(":bob!bob@bob PRIVMSG #c :\u{1}ACTION waves\u{1}").unwrap();
        assert_eq!(m.author, "bob");
        assert_eq!(m.text, "waves");
    }
}
