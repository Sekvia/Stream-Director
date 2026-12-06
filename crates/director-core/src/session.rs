//! Keeps the avatar on screen across Anam's session time limits.
//!
//! Every Anam session ends at the plan's conversation limit (Free 3 min, Starter 5, Explorer 10)
//! or Anam's platform maximum of 2 hours. Before that happens the director either:
//! - **seamless**: starts the next session in the background and swaps to it between two sentences
//!   (needs a plan that allows 2+ sessions at once), or
//! - **quick restart**: restarts between two sentences (a few seconds without the avatar).

use crate::config::{HandoverMode, Settings};

/// Anam ends every session after 2 hours, on every plan.
pub const PLATFORM_MAX_SECS: f64 = 7200.0;
/// Plan conversation limits, used to recognise when Anam ended a session for time.
const KNOWN_LIMITS: [f64; 7] = [180.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0, 7200.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    Seamless,
    QuickRestart,
    Off,
}

impl Strategy {
    pub fn label(self) -> &'static str {
        match self {
            Strategy::Seamless => "seamless",
            Strategy::QuickRestart => "quick restart",
            Strategy::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// Background session is starting.
    Preparing { since: f64 },
    /// Background session is live; swap at the next pause.
    Ready,
    /// Restart at the next pause.
    PendingRestart,
    /// Swap/restart sent; waiting for the new session to report in.
    Swapping { since: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockAction {
    Prepare,
    Commit,
    Restart,
    Cancel,
}

#[derive(Default, Debug)]
pub struct SessionClock {
    pub started_at: Option<f64>,
    /// Concurrent sessions the plan allows (from Anam's API).
    pub concurrency: Option<u32>,
    /// Session length learned from Anam ending a session for time.
    pub learned_limit: Option<f64>,
    pub phase: Phase,
    /// Seamless failed because the plan doesn't allow a second session: use quick restarts.
    pub seamless_unavailable: bool,
    /// Seamless failed for this session only (e.g. slow start): quick restart this time.
    skip_seamless_once: bool,
}

/// Plan length guessed from the number of concurrent sessions the plan allows.
pub fn limit_from_concurrency(c: u32) -> f64 {
    match c {
        0 | 1 => 180.0, // Free (Starter is 5 min: set it in Settings if that's your plan)
        2..=4 => 600.0, // Explorer
        _ => PLATFORM_MAX_SECS, // Growth and above
    }
}

impl SessionClock {
    /// The session time limit in seconds. Always known: at worst Anam's 2-hour maximum.
    pub fn limit(&self, s: &Settings) -> f64 {
        let base = if s.session_limit_minutes > 0 {
            s.session_limit_minutes as f64 * 60.0
        } else {
            self.learned_limit
                .or_else(|| self.concurrency.map(limit_from_concurrency))
                .unwrap_or(PLATFORM_MAX_SECS)
        };
        let mut limit = base.min(PLATFORM_MAX_SECS);
        if s.max_session_seconds > 0 {
            limit = limit.min(s.max_session_seconds as f64);
        }
        limit
    }

    pub fn strategy(&self, s: &Settings) -> Strategy {
        let seamless_ok = !self.seamless_unavailable;
        match s.handover_mode {
            HandoverMode::Off => Strategy::Off,
            HandoverMode::QuickRestart => Strategy::QuickRestart,
            HandoverMode::Seamless if seamless_ok => Strategy::Seamless,
            HandoverMode::Seamless => Strategy::QuickRestart,
            HandoverMode::Auto => match self.concurrency {
                Some(c) if c >= 2 && seamless_ok => Strategy::Seamless,
                _ => Strategy::QuickRestart,
            },
        }
    }

    pub fn secs_left(&self, now: f64, s: &Settings) -> Option<f64> {
        self.started_at
            .map(|start| (self.limit(s) - (now - start)).max(0.0))
    }

    /// While true, the host doesn't start new lines (a swap or restart is about to happen).
    pub fn holds_lines(&self) -> bool {
        matches!(
            self.phase,
            Phase::Ready | Phase::PendingRestart | Phase::Swapping { .. }
        )
    }

    /// Called several times a second. `speaking` = a line is being written or spoken.
    pub fn tick(&mut self, now: f64, s: &Settings, speaking: bool) -> Option<ClockAction> {
        let start = self.started_at?;
        let limit = self.limit(s);
        let left = limit - (now - start);
        let seamless_lead = (limit * 0.25).clamp(8.0, 45.0);
        let restart_lead = (limit * 0.12).clamp(4.0, 20.0);
        let mut strategy = self.strategy(s);
        if strategy == Strategy::Seamless && self.skip_seamless_once {
            strategy = Strategy::QuickRestart;
        }
        match self.phase {
            Phase::Idle => match strategy {
                Strategy::Seamless if left <= seamless_lead => {
                    self.phase = Phase::Preparing { since: now };
                    Some(ClockAction::Prepare)
                }
                Strategy::QuickRestart if left <= restart_lead => {
                    self.phase = Phase::PendingRestart;
                    None
                }
                _ => None,
            },
            Phase::Preparing { since } => {
                if now - since > 30.0 || left <= 2.0 {
                    // Too slow: give up on seamless for this session and restart instead.
                    self.skip_seamless_once = true;
                    self.phase = Phase::Idle;
                    Some(ClockAction::Cancel)
                } else {
                    None
                }
            }
            Phase::Ready if !speaking || left <= 3.0 => {
                self.phase = Phase::Swapping { since: now };
                Some(ClockAction::Commit)
            }
            Phase::PendingRestart if !speaking || left <= 3.0 => {
                self.phase = Phase::Swapping { since: now };
                Some(ClockAction::Restart)
            }
            Phase::Swapping { since } if now - since > 25.0 => {
                self.phase = Phase::Idle;
                None
            }
            _ => None,
        }
    }

    pub fn on_started(&mut self, now: f64) {
        self.started_at = Some(now);
        self.phase = Phase::Idle;
        self.skip_seamless_once = false;
    }

    pub fn on_ready(&mut self) {
        if matches!(self.phase, Phase::Preparing { .. }) {
            self.phase = Phase::Ready;
        }
    }

    pub fn on_failed(&mut self, reason: &str) {
        let r = reason.to_lowercase();
        if r.contains("429")
            || r.contains("concurren")
            || r.contains("too many")
            || r.contains("limit")
        {
            self.seamless_unavailable = true;
        }
        self.skip_seamless_once = true;
        if !matches!(self.phase, Phase::Swapping { .. }) {
            self.phase = Phase::Idle;
        }
    }

    /// Anam ended the session (not us). If it ran for about a known plan length, remember it.
    /// Returns the learned limit when it changed.
    pub fn on_ended(&mut self, now: f64, s: &Settings) -> Option<f64> {
        let mut learned = None;
        if let Some(start) = self.started_at.take() {
            let ran = now - start;
            let expected = self.limit(s);
            if let Some(k) = KNOWN_LIMITS
                .iter()
                .copied()
                .find(|k| (ran - k).abs() <= 12.0)
            {
                if k < expected - 1.0 && s.session_limit_minutes == 0 {
                    self.learned_limit = Some(k);
                    learned = Some(k);
                }
            }
        }
        self.phase = Phase::Idle;
        self.skip_seamless_once = false;
        learned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(mode: HandoverMode) -> Settings {
        Settings {
            handover_mode: mode,
            ..Settings::default()
        }
    }

    #[test]
    fn limits() {
        let s = settings(HandoverMode::Auto);
        let mut c = SessionClock::default();
        assert_eq!(c.limit(&s), 7200.0); // unknown plan: still Anam's 2-hour max
        c.concurrency = Some(3);
        assert_eq!(c.limit(&s), 600.0);
        c.concurrency = Some(5);
        assert_eq!(c.limit(&s), 7200.0);
        let mut s2 = s.clone();
        s2.session_limit_minutes = 5;
        assert_eq!(c.limit(&s2), 300.0);
        s2.max_session_seconds = 120;
        assert_eq!(c.limit(&s2), 120.0);
    }

    #[test]
    fn auto_strategy_follows_concurrency() {
        let s = settings(HandoverMode::Auto);
        let mut c = SessionClock::default();
        assert_eq!(c.strategy(&s), Strategy::QuickRestart);
        c.concurrency = Some(3);
        assert_eq!(c.strategy(&s), Strategy::Seamless);
        c.on_failed("session token failed (429): too many concurrent sessions");
        assert_eq!(c.strategy(&s), Strategy::QuickRestart);
        assert_eq!(c.strategy(&settings(HandoverMode::Off)), Strategy::Off);
    }

    #[test]
    fn seamless_prepares_then_swaps_at_a_pause() {
        let s = settings(HandoverMode::Seamless);
        let mut c = SessionClock {
            concurrency: Some(3),
            ..Default::default()
        };
        c.on_started(0.0); // 600 s limit, lead 45 s
        assert_eq!(c.tick(500.0, &s, false), None);
        assert_eq!(c.tick(556.0, &s, false), Some(ClockAction::Prepare));
        assert!(!c.holds_lines());
        c.on_ready();
        assert!(c.holds_lines());
        // Mid-sentence: wait.
        assert_eq!(c.tick(560.0, &s, true), None);
        // Pause: swap.
        assert_eq!(c.tick(562.0, &s, false), Some(ClockAction::Commit));
        c.on_started(563.0);
        assert!(!c.holds_lines());
        assert_eq!(c.secs_left(563.0, &s), Some(600.0));
    }

    #[test]
    fn seamless_forces_swap_at_the_last_moment() {
        let s = settings(HandoverMode::Seamless);
        let mut c = SessionClock {
            concurrency: Some(3),
            ..Default::default()
        };
        c.on_started(0.0);
        c.tick(560.0, &s, true);
        c.on_ready();
        assert_eq!(c.tick(590.0, &s, true), None);
        assert_eq!(c.tick(597.5, &s, true), Some(ClockAction::Commit));
    }

    #[test]
    fn slow_or_failed_seamless_falls_back_to_restart() {
        let s = settings(HandoverMode::Seamless);
        let mut c = SessionClock {
            concurrency: Some(3),
            ..Default::default()
        };
        c.on_started(0.0);
        assert_eq!(c.tick(556.0, &s, false), Some(ClockAction::Prepare));
        assert_eq!(c.tick(590.0, &s, false), Some(ClockAction::Cancel));
        // Now restarts at the next pause.
        assert_eq!(c.tick(591.0, &s, false), None);
        assert_eq!(c.phase, Phase::PendingRestart);
        assert_eq!(c.tick(591.5, &s, false), Some(ClockAction::Restart));
    }

    #[test]
    fn quick_restart_waits_for_a_pause() {
        let s = settings(HandoverMode::Auto);
        let mut c = SessionClock {
            concurrency: Some(1),
            ..Default::default()
        }; // Free: 180 s
        c.on_started(0.0);
        assert_eq!(c.tick(150.0, &s, false), None);
        assert_eq!(c.tick(160.0, &s, true), None);
        assert!(c.holds_lines());
        assert_eq!(c.tick(165.0, &s, true), None);
        assert_eq!(c.tick(168.0, &s, false), Some(ClockAction::Restart));
    }

    #[test]
    fn off_does_nothing() {
        let s = settings(HandoverMode::Off);
        let mut c = SessionClock {
            concurrency: Some(1),
            ..Default::default()
        };
        c.on_started(0.0);
        assert_eq!(c.tick(179.0, &s, false), None);
        assert!(!c.holds_lines());
    }

    #[test]
    fn learns_the_plan_length_from_anam_ending_sessions() {
        let s = settings(HandoverMode::Auto);
        let mut c = SessionClock::default(); // unknown: assumes 2 h
        c.on_started(0.0);
        assert_eq!(c.on_ended(301.0, &s), Some(300.0)); // ended at ~5 min: Starter
        assert_eq!(c.limit(&s), 300.0);
        // A random disconnect is not mistaken for a limit.
        c.on_started(1000.0);
        assert_eq!(c.on_ended(1100.0, &s), None);
        assert_eq!(c.limit(&s), 300.0);
    }
}
