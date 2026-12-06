//! Messages that flow between the engine, the control panel and the overlay page.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Youtube,
    Twitch,
    Kick,
}

impl Platform {
    pub fn label(self) -> &'static str {
        match self {
            Platform::Youtube => "YouTube",
            Platform::Twitch => "Twitch",
            Platform::Kick => "Kick",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub id: u64,
    pub platform: Platform,
    pub author: String,
    pub text: String,
    /// Seconds since the director started.
    pub at: f64,
}

/// Why the host said a line.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LineSource {
    Screen,
    Chat,
    Bridge,
    Host,
    Manual,
    Filler,
}

/// Events shown in the control panel.
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEvent {
    Log { level: LogLevel, text: String },
    /// A line the host is saying. Sent repeatedly while it streams in (`done` = finished).
    Line { id: String, source: LineSource, text: String, done: bool, latency_ms: Option<u64> },
    Chat { message: ChatMessage },
    Status(Status),
    FeedScores { scores: Vec<FeedScore> },
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub running: bool,
    pub quiet: bool,
    pub preset: String,
    pub dry_run: bool,
    pub overlay_connected: bool,
    pub avatar_live: bool,
    pub obs_connected: bool,
    pub chat_rate_per_min: f32,
    pub speaking: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct FeedScore {
    pub label: String,
    pub change: f32,
    pub ok: bool,
}

/// Engine -> overlay page (over the local WebSocket).
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverlayCommand {
    /// Start (or restart) the avatar session.
    StartSession { mic: bool },
    StopSession,
    SayStart { id: String },
    SayChunk { id: String, text: String },
    SayEnd { id: String },
    Interrupt,
}

/// Overlay page -> engine.
#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverlayEvent {
    Hello,
    SessionStarted,
    SessionEnded { reason: String },
    /// The persona finished speaking a line.
    SpeechDone { id: Option<String> },
    /// The streamer said something into the mic (co-host mode).
    HostSaid { text: String },
    Error { text: String },
}
