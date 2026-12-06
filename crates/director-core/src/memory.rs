//! What the host remembers during a stream: what it said, recent chat, and a running summary.

use crate::events::{ChatMessage, LineSource};
use std::collections::VecDeque;

const MAX_LINES: usize = 30;
const MAX_CHAT: usize = 200;
/// Chat older than this is not answered any more.
const CHAT_FRESH_SECS: f64 = 90.0;
const RATE_WINDOW_SECS: f64 = 60.0;

#[derive(Clone, Debug)]
pub struct SaidLine {
    pub at: f64,
    pub source: LineSource,
    pub text: String,
}

#[derive(Default)]
pub struct Memory {
    pub lines: VecDeque<SaidLine>,
    pub chat: VecDeque<ChatMessage>,
    /// Highest chat id that has been answered or skipped.
    answered_up_to: u64,
    pub summary: String,
    /// Lines + chat since the last summary (used to decide when to summarise).
    pub since_summary: usize,
}

impl Memory {
    pub fn add_line(&mut self, at: f64, source: LineSource, text: String) {
        if text.trim().is_empty() {
            return;
        }
        self.lines.push_back(SaidLine { at, source, text });
        while self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
        self.since_summary += 1;
    }

    pub fn add_chat(&mut self, m: ChatMessage) {
        self.chat.push_back(m);
        while self.chat.len() > MAX_CHAT {
            self.chat.pop_front();
        }
        self.since_summary += 1;
    }

    /// Unanswered chat that is still fresh, oldest first.
    pub fn pending_chat(&self, now: f64) -> Vec<&ChatMessage> {
        self.chat
            .iter()
            .filter(|m| {
                m.id > self.answered_up_to
                    && now - m.at <= CHAT_FRESH_SECS
                    && worth_answering(&m.text)
            })
            .collect()
    }

    /// Marks everything up to and including `id` as handled.
    pub fn mark_answered(&mut self, id: u64) {
        self.answered_up_to = self.answered_up_to.max(id);
    }

    /// Recent chat (answered or not) for context, newest last.
    pub fn recent_chat(&self, n: usize) -> Vec<&ChatMessage> {
        let skip = self.chat.len().saturating_sub(n);
        self.chat.iter().skip(skip).collect()
    }

    pub fn chat_rate_per_min(&self, now: f64) -> f32 {
        let count = self
            .chat
            .iter()
            .filter(|m| now - m.at <= RATE_WINDOW_SECS)
            .count();
        (count as f64 * 60.0 / RATE_WINDOW_SECS) as f32
    }

    pub fn recent_lines(&self, n: usize) -> Vec<&SaidLine> {
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).collect()
    }

    /// Screen vs chat turns among the last `n` lines.
    pub fn turn_mix(&self, n: usize) -> (u32, u32) {
        let mut chat = 0;
        let mut screen = 0;
        for l in self.recent_lines(n) {
            match l.source {
                LineSource::Chat => chat += 1,
                LineSource::Screen | LineSource::Filler => screen += 1,
                LineSource::Bridge => {
                    chat += 1;
                    screen += 1;
                }
                LineSource::Host | LineSource::Manual => {}
            }
        }
        (chat, screen)
    }
}

/// Filters out spam that isn't worth a reply: single emotes, "lol", repeated characters, bot commands.
pub fn worth_answering(text: &str) -> bool {
    let without_emotes = strip_emote_names(text);
    let t = without_emotes.trim();
    if t.starts_with('!') {
        return false;
    }
    let letters = t.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 3 {
        return false;
    }
    let lower = t.to_lowercase();
    const SHORT_NOISE: [&str; 8] = ["lol", "lmao", "kek", "xd", "hi", "gg", "pog", "w"];
    if SHORT_NOISE.contains(&lower.as_str()) {
        return false;
    }
    // "aaaaaaa" or "hahahaha"
    let distinct: std::collections::HashSet<char> =
        lower.chars().filter(|c| c.is_alphabetic()).collect();
    distinct.len() >= 3
}

/// Removes ":EmoteName:" tokens (how Kick emotes arrive), so emote-only messages count as noise.
fn strip_emote_names(text: &str) -> String {
    text.split_whitespace()
        .flat_map(|word| word.split("::").map(str::to_string).collect::<Vec<_>>())
        .filter(|w| {
            let inner = w.trim_matches(':');
            !(w.starts_with(':')
                && w.ends_with(':')
                && w.len() > 2
                && inner.chars().all(|c| c.is_alphanumeric() || c == '_'))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Platform;

    fn msg(id: u64, at: f64, text: &str) -> ChatMessage {
        ChatMessage {
            id,
            platform: Platform::Twitch,
            author: "viewer".into(),
            text: text.into(),
            at,
        }
    }

    #[test]
    fn pending_chat_respects_answered_freshness_and_noise() {
        let mut m = Memory::default();
        m.add_chat(msg(1, 0.0, "what city is the left feed?"));
        m.add_chat(msg(2, 50.0, "lol"));
        m.add_chat(msg(3, 60.0, "is that the parliament building?"));
        assert_eq!(m.pending_chat(100.0).len(), 1); // id 1 too old, id 2 noise
        m.mark_answered(3);
        assert!(m.pending_chat(100.0).is_empty());
    }

    #[test]
    fn noise_filter() {
        assert!(!worth_answering("!discord"));
        assert!(!worth_answering("hahahahaha"));
        assert!(!worth_answering("😂😂"));
        assert!(worth_answering("how long have you been editing this?"));
        assert!(!worth_answering(":CaptFail: :KEKW:"));
        assert!(!worth_answering(":A::B:"));
        assert!(worth_answering(":CaptFail: is that real though?"));
    }

    #[test]
    fn rate_and_mix() {
        let mut m = Memory::default();
        for i in 0..30 {
            m.add_chat(msg(i, 100.0 + i as f64, "hello there friend"));
        }
        assert_eq!(m.chat_rate_per_min(130.0), 30.0);
        m.add_line(1.0, LineSource::Chat, "a".into());
        m.add_line(2.0, LineSource::Screen, "b".into());
        m.add_line(3.0, LineSource::Bridge, "c".into());
        assert_eq!(m.turn_mix(10), (2, 2));
    }
}
