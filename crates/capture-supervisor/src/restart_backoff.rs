//! When a failed capture helper restarts, and when the capture gives up. Std only, and the
//! caller passes the time, so the policy runs the same on any clock.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The wait before each restart.
const RESTART_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// One failure more than `RESTART_DELAYS` has waits, within `FAILURE_WINDOW`, ends the restarts.
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// The failures of the helper of one call.
#[derive(Debug, Default)]
pub(crate) struct RestartBackoff {
    failures: VecDeque<Instant>,
}

/// What to do after one failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restart {
    /// Start a new helper after `delay`. `attempt` counts from 1.
    After { delay: Duration, attempt: u8 },
    /// Every delay was used within the window.
    GiveUp,
}

impl RestartBackoff {
    pub(crate) fn note_failure(&mut self, now: Instant) -> Restart {
        self.failures.push_back(now);
        while self
            .failures
            .front()
            .is_some_and(|failed_at| now.duration_since(*failed_at) > FAILURE_WINDOW)
        {
            self.failures.pop_front();
        }
        let failure_count = self.failures.len();
        match RESTART_DELAYS.get(failure_count.saturating_sub(1)) {
            Some(delay) => Restart::After {
                delay: *delay,
                attempt: u8::try_from(failure_count).unwrap_or(u8::MAX),
            },
            None => Restart::GiveUp,
        }
    }

    /// A run delivered audio: the helper works again.
    pub(crate) fn note_recording(&mut self) {
        self.failures.clear();
    }
}
