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
    Log {
        level: LogLevel,
        text: String,
    },
    /// A line the host is saying. Sent repeatedly while it streams in (`done` = finished).
    Line {
        id: String,
        source: LineSource,
        text: String,
        done: bool,
        latency_ms: Option<u64>,
    },
    Chat {
        message: ChatMessage,
    },
    Status(Status),
    FeedScores {
        scores: Vec<FeedScore>,
    },
    /// Co-host mic level for the meters (a few times a second). `device` empty = the mic is off.
    MicLevel {
        level: f32,
        /// The mic was held back because the host was talking (pause option).
        paused: bool,
        device: String,
        /// From the Settings test button rather than a live stream.
        test: bool,
    },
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
    /// Waiting for Claude's first words (shown as "Thinking…").
    pub thinking: bool,
    /// Seconds until the avatar session reaches its time limit (None = unknown / no limit).
    pub session_secs_left: Option<u32>,
    /// "seamless", "quick restart", "off" or "detecting".
    pub handover: String,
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
    StartSession {
        mic: bool,
    },
    StopSession,
    SayStart {
        id: String,
    },
    SayChunk {
        id: String,
        text: String,
    },
    SayEnd {
        id: String,
    },
    Interrupt,
    /// Start the next avatar session in the background (hidden) for a seamless swap.
    PrepareHandover {
        mic: bool,
    },
    /// Swap to the prepared session now and close the old one.
    CommitHandover,
    /// Throw away the prepared session.
    CancelHandover,
}

/// Overlay page -> engine.
#[derive(Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverlayEvent {
    Hello,
    SessionStarted,
    SessionEnded {
        reason: String,
    },
    /// The persona finished speaking a line.
    SpeechDone {
        id: Option<String>,
    },
    /// The streamer said something into the mic (co-host mode).
    HostSaid {
        text: String,
    },
    /// The background session is live and ready to swap in.
    HandoverReady,
    /// The background session could not start (e.g. the plan allows only one session at a time).
    HandoverFailed {
        reason: String,
    },
    Error {
        text: String,
    },
}
