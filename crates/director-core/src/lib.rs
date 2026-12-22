//! Stream Director engine.
//!
//! - `engine`: the director loop (decides when the AI host speaks and what about)
//! - `algorithm`: the decision rules for each stream style
//! - `brain`: prompts and streaming replies from Claude
//! - `capture`: OBS screenshots, window capture and change detection
//! - `chat`: Twitch and YouTube chat readers
//! - `anam`: Anam avatar session tokens
//! - `mic`: co-host microphone capture (shared with OBS) for the avatar's ears
//! - `names`: turns chat usernames into names the host can say
//! - `server`: local server for the OBS overlay page

pub mod algorithm;
pub mod anam;
pub mod brain;
pub mod capture;
pub mod chat;
pub mod config;
pub mod engine;
pub mod events;
pub mod memory;
pub mod mic;
pub mod names;
pub mod secrets;
pub mod server;
pub mod session;

pub use engine::Director;
