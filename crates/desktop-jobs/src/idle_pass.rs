//! The clock of a pass the host runs while its queue is idle: the fragment release pass and the
//! archive sweep. The first pass is due at once, so a host start runs each.

use std::time::{Duration, Instant};

/// When a pass last started, and how long it waits before the next.
pub(crate) struct PassClock {
    interval: Duration,
    last_start: Option<Instant>,
}

impl PassClock {
    pub(crate) const fn every(interval: Duration) -> Self {
        Self {
            interval,
            last_start: None,
        }
    }

    /// `true` when the interval has passed since the last start; the pass then starts now.
    pub(crate) fn start_if_due(&mut self) -> bool {
        if self
            .last_start
            .is_some_and(|last_start| last_start.elapsed() < self.interval)
        {
            return false;
        }
        self.last_start = Some(Instant::now());
        true
    }
}
