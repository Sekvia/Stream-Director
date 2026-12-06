//! Live chat readers. Each one runs as a background task and sends messages into a channel.
//! Kick is planned next (its chat access needs separate verification).

pub mod twitch;
pub mod youtube;

use crate::events::{LogLevel, Platform};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct IncomingChat {
    pub platform: Platform,
    pub author: String,
    pub text: String,
}

pub type Logger = Arc<dyn Fn(LogLevel, String) + Send + Sync>;
