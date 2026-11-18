//! The source connection lifecycle: `NeedsAuth`, `Healthy`, `Degraded`, `Paused`. One enum, one
//! pure `step`, and the pull schedule as data.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use strum::{Display, IntoStaticStr};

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

/// The state of one source connection. Stored as JSON in one column; the store checks the tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConnectionState {
    /// The credential is missing, revoked or short of a scope. No pull runs until a sign-in.
    NeedsAuth {
        problem: AuthProblem,
    },
    Healthy,
    /// The last `failures` pulls in a row failed with faults that clear by themselves.
    Degraded {
        failures: u32,
        fault: PullFault,
    },
    /// The owner paused the source. No pull runs until a resume.
    Paused,
}

/// Why a connection needs a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AuthProblem {
    /// No credential is stored for the account.
    NotSignedIn,
    /// The provider refused the stored credential: revoked, expired or from another client.
    Revoked,
    /// The grant lacks a scope the source needs.
    MissingScope,
    /// The provider refused the OAuth client, or its secret is not stored.
    ClientRefused,
}

/// A pull failure that clears by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Display, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PullFault {
    /// No connection, a timeout, or a dropped reply.
    Network,
    /// The provider asked the client to slow down.
    RateLimited,
    /// The provider answered with a server error.
    Service,
    /// The reply did not parse. A code fix may be needed; the backoff keeps the noise down.
    Unreadable,
}

impl PullFault {
    pub(crate) const fn error_kind(self) -> &'static str {
        match self {
            Self::Network => "source.network",
            Self::RateLimited => "source.rate_limited",
            Self::Service => "source.service",
            Self::Unreadable => "source.unreadable",
        }
    }
}

/// What happened to a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEvent {
    SignedIn,
    PullSucceeded,
    NeededAuth(AuthProblem),
    Faulted(PullFault),
    Paused,
    Resumed,
}

impl ConnectionState {
    /// The stored and shown name of the state.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NeedsAuth { .. } => "needs_auth",
            Self::Healthy => "healthy",
            Self::Degraded { .. } => "degraded",
            Self::Paused => "paused",
        }
    }
}

/// The state after `event`. Pure and total: a pause holds until a resume, whatever a pull that
/// was already running reports.
#[must_use]
pub fn step(state: ConnectionState, event: ConnectionEvent) -> ConnectionState {
    use ConnectionEvent as E;
    use ConnectionState as S;
    match (state, event) {
        (_, E::Paused)
        | (S::Paused, E::SignedIn | E::PullSucceeded | E::NeededAuth(_) | E::Faulted(_)) => {
            S::Paused
        }
        (_, E::SignedIn | E::PullSucceeded) | (S::Paused, E::Resumed) => S::Healthy,
        // A fault cannot clear a missing sign-in: only a sign-in can.
        (_, E::NeededAuth(problem)) | (S::NeedsAuth { problem }, E::Faulted(_)) => {
            S::NeedsAuth { problem }
        }
        (S::Healthy, E::Faulted(fault)) => S::Degraded { failures: 1, fault },
        (S::Degraded { failures, .. }, E::Faulted(fault)) => S::Degraded {
            failures: failures.saturating_add(1),
            fault,
        },
        (state @ (S::NeedsAuth { .. } | S::Healthy | S::Degraded { .. }), E::Resumed) => state,
    }
}

/// When a connection pulls next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextPull {
    After(Duration),
    AfterSignIn,
    AfterResume,
}

#[must_use]
pub fn next_pull(state: ConnectionState) -> NextPull {
    match state {
        ConnectionState::NeedsAuth { .. } => NextPull::AfterSignIn,
        ConnectionState::Healthy => NextPull::After(POLL_INTERVAL),
        ConnectionState::Degraded { failures, .. } => {
            let index = usize::try_from(failures.saturating_sub(1)).unwrap_or(usize::MAX);
            let delay = DEGRADED_DELAYS
                .get(index)
                .or(DEGRADED_DELAYS.last())
                .copied()
                .unwrap_or(POLL_INTERVAL);
            NextPull::After(delay)
        }
        ConnectionState::Paused => NextPull::AfterResume,
    }
}
