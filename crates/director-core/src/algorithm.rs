//! The decision rules: given what is going on, should the host speak now, and about what?
//!
//! This is a pure function on purpose, so every algorithm is easy to test and to tune.
//! New algorithms are added as a new `Algorithm` variant plus a branch in `decide`.

use crate::config::{Algorithm, Preset};

#[derive(Clone, Debug, Default)]
pub struct FeedState {
    /// How much the picture changed since the host last talked about this feed (0..1).
    pub change_since_comment: f32,
    /// Seconds since the host last talked about this feed (large if never).
    pub secs_since_comment: f32,
    /// False if the feed could not be captured.
    pub available: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DecisionInput {
    /// Since the host last spoke *or* last decided there was nothing to say (paces the attempts).
    pub secs_since_last_line: f32,
    /// Since the host last actually said something ("Say something after" counts from here).
    pub secs_since_spoken: f32,
    pub speaking: bool,
    /// The streamer typed something for the host to say.
    pub has_manual: bool,
    /// The streamer spoke to the host through the mic (co-host mode).
    pub has_host_speech: bool,
    /// Unanswered chat messages worth answering.
    pub pending_chat: usize,
    pub chat_rate_per_min: f32,
    /// Feeds being watched. In OBS-program mode this has one entry.
    pub feeds: Vec<FeedState>,
    /// Recent turn mix, used to balance screen vs chat.
    pub recent_chat_turns: u32,
    pub recent_screen_turns: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Say what the streamer typed (rewritten in the host's voice).
    Manual,
    /// Answer the streamer (co-host mode).
    Host,
    /// Comment on a feed.
    Screen { feed: usize },
    /// Answer chat.
    Chat,
    /// Comment on a feed and weave in what chat is saying.
    Bridge { feed: usize },
    /// Nothing triggered, but it has been quiet too long.
    Filler { feed: Option<usize> },
}

/// Bonus per second for feeds that haven't been mentioned for a while, so rotation is fair.
const ROTATION_BONUS_PER_SEC: f32 = 0.004;

fn best_feed(input: &DecisionInput) -> Option<(usize, f32)> {
    input
        .feeds
        .iter()
        .enumerate()
        .filter(|(_, f)| f.available)
        .map(|(i, f)| {
            let score =
                f.change_since_comment + ROTATION_BONUS_PER_SEC * f.secs_since_comment.min(120.0);
            (i, score, f.change_since_comment)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _, change)| (i, change))
}

/// The chat share the algorithm aims for right now.
pub fn effective_chat_weight(p: &Preset, chat_rate_per_min: f32) -> f32 {
    match p.algorithm {
        Algorithm::Adaptive | Algorithm::FeedRotation => {
            let busy = if p.chat_busy_rate > 0.0 {
                p.chat_busy_rate
            } else {
                20.0
            };
            let factor = (chat_rate_per_min / busy).clamp(0.25, 1.5);
            (p.chat_weight * factor).min(0.95)
        }
        _ => p.chat_weight,
    }
}

pub fn decide(input: &DecisionInput, p: &Preset) -> Option<Action> {
    if input.speaking {
        return None;
    }
    if input.has_manual {
        return Some(Action::Manual);
    }
    if input.has_host_speech {
        return Some(Action::Host);
    }
    let since = input.secs_since_last_line;
    if since < p.min_gap_secs {
        return None;
    }

    let best = best_feed(input);
    let significant = best.map(|(_, c)| c >= p.change_threshold).unwrap_or(false);
    // "Say something after": measured from the last line actually spoken, so attempts where the
    // host had nothing to say don't keep pushing it back.
    let forced = p.max_gap_secs > 0.0 && input.secs_since_spoken >= p.max_gap_secs;
    let chat_pending = input.pending_chat > 0;
    let total_turns = input.recent_chat_turns + input.recent_screen_turns;
    let chat_share = if total_turns == 0 {
        0.0
    } else {
        input.recent_chat_turns as f32 / total_turns as f32
    };
    let weight = effective_chat_weight(p, input.chat_rate_per_min);
    let feed = best.map(|(i, _)| i);

    match p.algorithm {
        Algorithm::ScreenFirst => {
            if significant {
                feed.map(|feed| Action::Screen { feed })
            } else if chat_pending && since >= p.min_gap_secs * 1.5 {
                Some(Action::Chat)
            } else if forced {
                Some(Action::Filler { feed })
            } else {
                None
            }
        }
        Algorithm::ChatFirst => {
            if chat_pending {
                Some(Action::Chat)
            } else if significant && since >= p.min_gap_secs * 1.5 {
                feed.map(|feed| Action::Screen { feed })
            } else if forced {
                Some(Action::Filler { feed })
            } else {
                None
            }
        }
        Algorithm::Balanced | Algorithm::Adaptive => {
            if chat_pending && chat_share < weight {
                Some(Action::Chat)
            } else if significant {
                feed.map(|feed| Action::Screen { feed })
            } else if chat_pending {
                Some(Action::Chat)
            } else if forced {
                Some(Action::Filler { feed })
            } else {
                None
            }
        }
        Algorithm::FeedRotation => match feed {
            // Constant commentary: after the minimum gap there is always something to say.
            Some(feed) if chat_pending && chat_share < weight => Some(Action::Bridge { feed }),
            Some(feed) => Some(Action::Screen { feed }),
            None if chat_pending => Some(Action::Chat),
            None => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::builtin_presets;

    fn preset(id: &str) -> Preset {
        builtin_presets().into_iter().find(|p| p.id == id).unwrap()
    }

    fn feed(change: f32, secs: f32) -> FeedState {
        FeedState {
            change_since_comment: change,
            secs_since_comment: secs,
            available: true,
        }
    }

    fn base() -> DecisionInput {
        DecisionInput {
            secs_since_last_line: 100.0,
            secs_since_spoken: 100.0,
            feeds: vec![feed(0.0, 0.0)],
            ..Default::default()
        }
    }

    #[test]
    fn never_talks_over_itself_or_too_soon() {
        let p = preset("gaming");
        let mut i = base();
        i.feeds = vec![feed(0.9, 0.0)];
        i.speaking = true;
        assert_eq!(decide(&i, &p), None);
        i.speaking = false;
        i.secs_since_last_line = p.min_gap_secs - 0.1;
        assert_eq!(decide(&i, &p), None);
    }

    #[test]
    fn manual_and_host_jump_the_queue() {
        let p = preset("gaming");
        let mut i = base();
        i.secs_since_last_line = 0.0;
        i.has_host_speech = true;
        assert_eq!(decide(&i, &p), Some(Action::Host));
        i.has_manual = true;
        assert_eq!(decide(&i, &p), Some(Action::Manual));
    }

    #[test]
    fn screen_first_reacts_to_change_then_chat_then_filler() {
        let p = preset("gaming");
        let mut i = base();
        i.feeds = vec![feed(0.5, 10.0)];
        i.pending_chat = 3;
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 0 }));
        i.feeds = vec![feed(0.01, 10.0)];
        assert_eq!(decide(&i, &p), Some(Action::Chat));
        i.pending_chat = 0;
        assert_eq!(decide(&i, &p), Some(Action::Filler { feed: Some(0) }));
        i.secs_since_last_line = p.max_gap_secs - 1.0;
        i.secs_since_spoken = p.max_gap_secs - 1.0;
        assert_eq!(decide(&i, &p), None);
    }

    #[test]
    fn say_something_after_counts_from_the_last_spoken_line() {
        // The host tried a few times and had nothing to say: the last attempt was just after the
        // minimum silence, but nothing has been spoken for longer than "say something after".
        for id in ["just_chatting", "browsing", "production", "gaming"] {
            let p = preset(id);
            let mut i = base();
            i.secs_since_last_line = p.min_gap_secs + 0.5;
            i.secs_since_spoken = p.max_gap_secs + 1.0;
            assert!(
                matches!(decide(&i, &p), Some(Action::Filler { .. })),
                "{id}: must fill the silence"
            );
            // Not yet: spoken recently.
            i.secs_since_spoken = p.max_gap_secs - 1.0;
            assert_eq!(decide(&i, &p), None, "{id}");
        }
    }

    #[test]
    fn chat_first_prefers_chat() {
        let p = preset("just_chatting");
        let mut i = base();
        i.feeds = vec![feed(0.9, 10.0)];
        i.pending_chat = 1;
        assert_eq!(decide(&i, &p), Some(Action::Chat));
        i.pending_chat = 0;
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 0 }));
    }

    #[test]
    fn balanced_keeps_the_mix() {
        let p = preset("production"); // chat_weight 0.5
        let mut i = base();
        i.feeds = vec![feed(0.9, 10.0)];
        i.pending_chat = 2;
        i.recent_chat_turns = 1;
        i.recent_screen_turns = 3; // chat share 0.25 < 0.5
        assert_eq!(decide(&i, &p), Some(Action::Chat));
        i.recent_chat_turns = 3;
        i.recent_screen_turns = 1; // chat share 0.75 > 0.5
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 0 }));
    }

    #[test]
    fn adaptive_weight_grows_with_chat_rate() {
        let p = preset("browsing");
        let quiet = effective_chat_weight(&p, 1.0);
        let busy = effective_chat_weight(&p, 100.0);
        assert!(quiet < p.chat_weight);
        assert!(busy > p.chat_weight);
        assert!(busy <= 0.95);
    }

    #[test]
    fn feed_rotation_is_constant_and_rotates() {
        let p = preset("protest");
        let mut i = base();
        // Feed 1 hasn't been mentioned for a long time; feed 0 changed slightly more.
        i.feeds = vec![feed(0.06, 2.0), feed(0.02, 90.0), feed(0.0, 0.0)];
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 1 }));
        // Even with no change at all it keeps talking.
        i.feeds = vec![feed(0.0, 5.0), feed(0.0, 1.0)];
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 0 }));
        // Busy chat gets bridged in.
        i.pending_chat = 5;
        i.chat_rate_per_min = 60.0;
        i.recent_screen_turns = 5;
        assert_eq!(decide(&i, &p), Some(Action::Bridge { feed: 0 }));
    }

    #[test]
    fn unavailable_feeds_are_skipped() {
        let p = preset("protest");
        let mut i = base();
        i.feeds = vec![
            FeedState {
                change_since_comment: 0.9,
                secs_since_comment: 99.0,
                available: false,
            },
            feed(0.0, 0.0),
        ];
        assert_eq!(decide(&i, &p), Some(Action::Screen { feed: 1 }));
        i.feeds = vec![];
        assert_eq!(decide(&i, &p), None);
        i.pending_chat = 1;
        assert_eq!(decide(&i, &p), Some(Action::Chat));
    }
}
