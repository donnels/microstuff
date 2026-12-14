//! Pure command rate limiting for the projector-screen controller
//! (`no_std`, host-tested; safety logic lives in screen-core).
//!
//! Owner-specified protective limits (normal-use protection against idiots
//! and runaway automation; the manual SW1/SW2 bypass remains the unlimited
//! physical path):
//! - Jogs: 10 per rolling minute AND 100 per rolling 24 h.
//! - Full travels (up/down): 10 per rolling hour.
//!
//! Windows are ROLLING: each admission records a timestamp; timestamps age
//! out once `ts + window <= now`, and the class is allowed again as soon as
//! its in-window count drops below the limit.
//!
//! STOP is never rate-limited and never recorded.
//!
//! SEMANTICS NOTE: the limiter counts ADMITTED commands. A command admitted
//! here but later rejected by the motion FSM (e.g. reversal guard) still
//! consumed its slot — conservative and intentional for a protective limit.

extern crate alloc;

use crate::Command;
use alloc::collections::VecDeque;

/// Owner limit: 10 jogs per rolling 60 s window.
pub const JOG_LIMIT_PER_MINUTE: usize = 10;
/// Owner limit: 100 jogs per rolling 24 h window.
pub const JOG_LIMIT_PER_DAY: usize = 100;
/// Owner limit: 10 full travels per rolling 60 min window.
pub const TRAVEL_LIMIT_PER_HOUR: usize = 10;

pub const JOG_MINUTE_WINDOW_MS: u64 = 60_000;
pub const JOG_DAY_WINDOW_MS: u64 = 86_400_000;
pub const TRAVEL_HOUR_WINDOW_MS: u64 = 3_600_000;

/// Which window rejected the command (machine-readable via [`Self::as_str`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateRejection {
    JogPerMinute,
    JogPerDay,
    TravelPerHour,
}

impl RateRejection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::JogPerMinute => "jog_per_minute",
            Self::JogPerDay => "jog_per_day",
            Self::TravelPerHour => "travel_per_hour",
        }
    }
}

/// Rolling-window admission limiter over three timestamp queues.
pub struct RateLimiter {
    jog_minute: VecDeque<u64>,
    jog_day: VecDeque<u64>,
    travel_hour: VecDeque<u64>,
}

/// Drop timestamps that have fully aged out of `window_ms` at `now_ms`.
fn prune(q: &mut VecDeque<u64>, window_ms: u64, now_ms: u64) {
    while q.front().is_some_and(|&ts| ts + window_ms <= now_ms) {
        q.pop_front();
    }
}

impl RateLimiter {
    pub const fn new() -> Self {
        Self {
            jog_minute: VecDeque::new(),
            jog_day: VecDeque::new(),
            travel_hour: VecDeque::new(),
        }
    }

    /// Admit `cmd` at wall-clock `now_ms` (uptime ms). On admit the timestamp
    /// is recorded in every window that governs the command class; on reject
    /// nothing is recorded.
    pub fn admit(&mut self, cmd: &Command, now_ms: u64) -> Result<(), RateRejection> {
        prune(&mut self.jog_minute, JOG_MINUTE_WINDOW_MS, now_ms);
        prune(&mut self.jog_day, JOG_DAY_WINDOW_MS, now_ms);
        prune(&mut self.travel_hour, TRAVEL_HOUR_WINDOW_MS, now_ms);
        match cmd {
            // Stop is a safety action: unlimited, unrecorded.
            Command::Stop => Ok(()),
            Command::JogUp | Command::JogDown => {
                if self.jog_minute.len() >= JOG_LIMIT_PER_MINUTE {
                    Err(RateRejection::JogPerMinute)
                } else if self.jog_day.len() >= JOG_LIMIT_PER_DAY {
                    Err(RateRejection::JogPerDay)
                } else {
                    self.jog_minute.push_back(now_ms);
                    self.jog_day.push_back(now_ms);
                    Ok(())
                }
            }
            Command::Up | Command::Down => {
                if self.travel_hour.len() >= TRAVEL_LIMIT_PER_HOUR {
                    Err(RateRejection::TravelPerHour)
                } else {
                    self.travel_hour.push_back(now_ms);
                    Ok(())
                }
            }
        }
    }

    /// Remaining allowances after pruning: (jog/min left, jog/day left,
    /// travel/hour left).
    pub fn remaining(&mut self, now_ms: u64) -> (usize, usize, usize) {
        prune(&mut self.jog_minute, JOG_MINUTE_WINDOW_MS, now_ms);
        prune(&mut self.jog_day, JOG_DAY_WINDOW_MS, now_ms);
        prune(&mut self.travel_hour, TRAVEL_HOUR_WINDOW_MS, now_ms);
        (
            JOG_LIMIT_PER_MINUTE.saturating_sub(self.jog_minute.len()),
            JOG_LIMIT_PER_DAY.saturating_sub(self.jog_day.len()),
            TRAVEL_LIMIT_PER_HOUR.saturating_sub(self.travel_hour.len()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenth_jog_allowed_eleventh_rejected_within_a_minute() {
        let mut rl = RateLimiter::new();
        for i in 0..JOG_LIMIT_PER_MINUTE {
            assert_eq!(rl.admit(&Command::JogUp, i as u64 * 1000), Ok(()));
        }
        assert_eq!(
            rl.admit(&Command::JogDown, 10_000),
            Err(RateRejection::JogPerMinute)
        );
    }

    #[test]
    fn rolling_window_recovers_as_timestamps_age_out() {
        let mut rl = RateLimiter::new();
        for i in 0..JOG_LIMIT_PER_MINUTE {
            assert_eq!(rl.admit(&Command::JogUp, i as u64 * 1000), Ok(()));
        }
        // Still inside the 60 s window: rejected.
        assert_eq!(
            rl.admit(&Command::JogUp, 59_999),
            Err(RateRejection::JogPerMinute)
        );
        // Past the window the earliest timestamp (t=0) expires: allowed again.
        assert_eq!(rl.admit(&Command::JogUp, 60_000), Ok(()));
        // And the one at t=1000 expires a second later.
        assert_eq!(rl.admit(&Command::JogUp, 61_000), Ok(()));
    }

    #[test]
    fn jog_day_limit_accumulates_across_minute_windows() {
        let mut rl = RateLimiter::new();
        // 100 jogs spread over 100 distinct minutes: every minute window sees
        // only one jog, but the 24 h window accumulates.
        for i in 0..JOG_LIMIT_PER_DAY {
            assert_eq!(rl.admit(&Command::JogUp, i as u64 * 61_000), Ok(()));
        }
        assert_eq!(
            rl.admit(&Command::JogDown, JOG_LIMIT_PER_DAY as u64 * 61_000),
            Err(RateRejection::JogPerDay)
        );
    }

    #[test]
    fn travel_window_is_independent_of_jog_windows() {
        let mut rl = RateLimiter::new();
        // Fill the travel hour window.
        for i in 0..TRAVEL_LIMIT_PER_HOUR {
            assert_eq!(rl.admit(&Command::Up, i as u64 * 1000), Ok(()));
        }
        assert_eq!(
            rl.admit(&Command::Down, 10_000),
            Err(RateRejection::TravelPerHour)
        );
        // Jogs are untouched by the travel queue.
        assert_eq!(rl.admit(&Command::JogUp, 10_100), Ok(()));
        // And vice versa: fill jogs; travel stays governed by its own window.
        let mut rl = RateLimiter::new();
        for i in 0..JOG_LIMIT_PER_MINUTE {
            assert_eq!(rl.admit(&Command::JogDown, i as u64 * 1000), Ok(()));
        }
        assert_eq!(rl.admit(&Command::Up, 10_000), Ok(()));
    }

    #[test]
    fn stop_is_never_limited_and_never_recorded() {
        let mut rl = RateLimiter::new();
        for i in 0..JOG_LIMIT_PER_DAY + 10 {
            assert_eq!(rl.admit(&Command::Stop, i as u64), Ok(()));
        }
        // No Stop timestamp was recorded anywhere.
        assert_eq!(rl.remaining(0), (JOG_LIMIT_PER_MINUTE, JOG_LIMIT_PER_DAY, TRAVEL_LIMIT_PER_HOUR));
    }

    #[test]
    fn prune_drops_only_expired_timestamps() {
        let mut rl = RateLimiter::new();
        // Travels admitted every 5 min: t = 0, 300k, 600k, 900k, 1.2M ms.
        for i in 0..5 {
            assert_eq!(rl.admit(&Command::Up, i as u64 * 300_000), Ok(()));
        }
        // now=3.6M: only t=0 satisfies ts+3.6M<=3.6M, so 4 remain in-window.
        assert_eq!(
            rl.remaining(3_600_000),
            (JOG_LIMIT_PER_MINUTE, JOG_LIMIT_PER_DAY, TRAVEL_LIMIT_PER_HOUR - 4)
        );
        // now=4.5M: t=0..900k expired (3.6M<=4.5M-t); t=1.2M expires at 4.8M,
        // so exactly 1 remains.
        assert_eq!(
            rl.remaining(4_500_000),
            (JOG_LIMIT_PER_MINUTE, JOG_LIMIT_PER_DAY, TRAVEL_LIMIT_PER_HOUR - 1)
        );
    }

    #[test]
    fn rejection_kinds_render_machine_strings() {
        assert_eq!(RateRejection::JogPerMinute.as_str(), "jog_per_minute");
        assert_eq!(RateRejection::JogPerDay.as_str(), "jog_per_day");
        assert_eq!(RateRejection::TravelPerHour.as_str(), "travel_per_hour");
    }
}
