//! The pull schedule over core's [`SourceConnection`] lifecycle, as data: how long each state
//! waits before the next pull.

use std::time::Duration;

use lifefs_core::{PullFault, SourceConnection};

/// How long a healthy connection waits between pulls.
pub const POLL_INTERVAL: Duration = Duration::from_mins(5);

/// The wait after the 1st, 2nd, 3rd and later failure in a row. A short table, so no backoff
/// library: the last delay repeats, and an hour outlasts a rate-limit window or a sleeping Mac.
pub const DEGRADED_DELAYS: [Duration; 4] = [
    Duration::from_mins(1),
    Duration::from_mins(5),
    Duration::from_mins(15),
    Duration::from_hours(1),
];

/// When a connection pulls next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextPull {
    After(Duration),
    AfterSignIn,
    AfterResume,
}

#[must_use]
pub fn next_pull(connection: &SourceConnection) -> NextPull {
    match connection {
        SourceConnection::NeedsAuth { .. } => NextPull::AfterSignIn,
        SourceConnection::Healthy { .. } => NextPull::After(POLL_INTERVAL),
        SourceConnection::Degraded { failures, .. } => {
            let index = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
            let delay = DEGRADED_DELAYS
                .get(index)
                .or(DEGRADED_DELAYS.last())
                .copied()
                .unwrap_or(POLL_INTERVAL);
            NextPull::After(delay)
        }
        SourceConnection::Paused { .. } => NextPull::AfterResume,
    }
}

/// The closed `error.kind` code a fault logs under.
pub(crate) const fn fault_error_kind(fault: PullFault) -> &'static str {
    match fault {
        PullFault::Network => "source.network",
        PullFault::RateLimited => "source.rate_limited",
        PullFault::Service => "source.service",
        PullFault::Unreadable => "source.unreadable",
    }
}
