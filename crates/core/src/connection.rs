//! The source connection lifecycle: whether a source can deliver observations now. One stored
//! state per source instance, a pure [`step`], and the legal moves as a table. The tray's
//! Sources rows are a projection of it.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};
use SourceConnectionEventKind as E;
use SourceConnectionState as S;

/// Where a source connection is. Every change goes through [`step`]. Each state carries the
/// time it began, so the tray can say how long a problem has lasted. Stored as JSON, tagged by
/// `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceConnection {
    /// The source has no working sign-in. Only the user can fix it. No pull runs.
    NeedsAuth {
        problem: AuthProblem,
        since: Timestamp,
    },
    Healthy {
        since: Timestamp,
    },
    /// The last `failures` checks in a row failed, the newest with `fault`. The source retries
    /// on its own, waiting longer after each failure.
    Degraded {
        fault: PullFault,
        failures: u32,
        since: Timestamp,
    },
    /// The user paused it. It reads nothing until resumed.
    Paused {
        since: Timestamp,
    },
}

impl SourceConnection {
    /// The state without its data: the stored `state` column.
    #[must_use]
    pub fn kind(&self) -> SourceConnectionState {
        match self {
            SourceConnection::NeedsAuth { .. } => SourceConnectionState::NeedsAuth,
            SourceConnection::Healthy { .. } => SourceConnectionState::Healthy,
            SourceConnection::Degraded { .. } => SourceConnectionState::Degraded,
            SourceConnection::Paused { .. } => SourceConnectionState::Paused,
        }
    }
}

/// Why a connection needs a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum AuthProblem {
    /// No credential is stored for the account.
    NotSignedIn,
    /// The provider refused the stored credential: revoked, expired or from another client.
    Revoked,
    /// The grant lacks a scope the source needs.
    MissingScope,
    /// The provider refused the OAuth client. A Google account's use health reports it too while
    /// the client id is stored without its secret.
    ClientRefused,
}

impl ClosedSet for AuthProblem {
    const FIELD: &'static str = "auth_problem";
}

/// A failed check that clears by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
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

impl ClosedSet for PullFault {
    const FIELD: &'static str = "pull_fault";
}

/// The name of a [`SourceConnection`] state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SourceConnectionState {
    NeedsAuth,
    Healthy,
    Degraded,
    Paused,
}

impl ClosedSet for SourceConnectionState {
    const FIELD: &'static str = "source_connection_state";
}

/// Everything that can happen to a source connection. Time comes in with the event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SourceConnectionEvent {
    /// The user signed in, or a stored sign-in proved valid.
    Authorized {
        at: Timestamp,
    },
    /// The service refused the sign-in, or it is missing.
    AuthLost {
        problem: AuthProblem,
        at: Timestamp,
    },
    CheckPassed {
        at: Timestamp,
    },
    CheckFailed {
        fault: PullFault,
        at: Timestamp,
    },
    PauseRequested {
        at: Timestamp,
    },
    /// The source runs a check right after, which moves it on if the resume was too hopeful.
    ResumeRequested {
        at: Timestamp,
    },
}

impl SourceConnectionEvent {
    #[must_use]
    pub fn kind(&self) -> SourceConnectionEventKind {
        match self {
            SourceConnectionEvent::Authorized { .. } => SourceConnectionEventKind::Authorized,
            SourceConnectionEvent::AuthLost { .. } => SourceConnectionEventKind::AuthLost,
            SourceConnectionEvent::CheckPassed { .. } => SourceConnectionEventKind::CheckPassed,
            SourceConnectionEvent::CheckFailed { .. } => SourceConnectionEventKind::CheckFailed,
            SourceConnectionEvent::PauseRequested { .. } => {
                SourceConnectionEventKind::PauseRequested
            }
            SourceConnectionEvent::ResumeRequested { .. } => {
                SourceConnectionEventKind::ResumeRequested
            }
        }
    }
}

/// The name of a [`SourceConnectionEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SourceConnectionEventKind {
    Authorized,
    AuthLost,
    CheckPassed,
    CheckFailed,
    PauseRequested,
    ResumeRequested,
}

impl ClosedSet for SourceConnectionEventKind {
    const FIELD: &'static str = "source_connection_event";
}

/// One legal move: in state `from`, event `event` may lead to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceConnectionTransitionRule {
    pub from: S,
    pub event: E,
    pub to: S,
}

const fn rule(from: S, event: E, to: S) -> SourceConnectionTransitionRule {
    SourceConnectionTransitionRule { from, event, to }
}

/// Every legal move. [`step`] rejects a move missing here; the inspector draws from it.
pub const SOURCE_CONNECTION_TRANSITIONS: &[SourceConnectionTransitionRule] = &[
    rule(S::NeedsAuth, E::Authorized, S::Healthy),
    rule(S::Healthy, E::Authorized, S::Healthy),
    rule(S::Degraded, E::Authorized, S::Healthy),
    rule(S::NeedsAuth, E::AuthLost, S::NeedsAuth),
    rule(S::Healthy, E::AuthLost, S::NeedsAuth),
    rule(S::Degraded, E::AuthLost, S::NeedsAuth),
    rule(S::Healthy, E::CheckPassed, S::Healthy),
    rule(S::Degraded, E::CheckPassed, S::Healthy),
    rule(S::Healthy, E::CheckFailed, S::Degraded),
    rule(S::Degraded, E::CheckFailed, S::Degraded),
    rule(S::NeedsAuth, E::PauseRequested, S::Paused),
    rule(S::Healthy, E::PauseRequested, S::Paused),
    rule(S::Degraded, E::PauseRequested, S::Paused),
    rule(S::Paused, E::ResumeRequested, S::Healthy),
];

/// An event that does not apply to the connection as it stands, such as a check result that
/// lands after a pause. Names the state and the event.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("source connection event {event} is not legal in state {from}")]
pub struct SourceConnectionTransitionError {
    pub from: SourceConnectionState,
    pub event: SourceConnectionEventKind,
}

/// Applies `event` to `current` and returns the state to write. A move that stays in the same
/// state keeps its `since`, so repeats of one report do not reset the clock. A pause holds
/// until a resume: a check result that lands on a paused connection is refused.
///
/// # Errors
/// Returns [`SourceConnectionTransitionError`] when the move is missing from
/// [`SOURCE_CONNECTION_TRANSITIONS`].
pub fn step(
    current: &SourceConnection,
    event: &SourceConnectionEvent,
) -> Result<SourceConnection, SourceConnectionTransitionError> {
    let next = propose(current, event);
    let from = current.kind();
    let candidate = rule(from, event.kind(), next.kind());
    if !SOURCE_CONNECTION_TRANSITIONS.contains(&candidate) {
        return Err(SourceConnectionTransitionError {
            from,
            event: event.kind(),
        });
    }
    Ok(next)
}

fn propose(current: &SourceConnection, event: &SourceConnectionEvent) -> SourceConnection {
    let (SourceConnection::NeedsAuth { since, .. }
    | SourceConnection::Healthy { since }
    | SourceConnection::Degraded { since, .. }
    | SourceConnection::Paused { since }) = current;
    let kept_since = |state: S, at: Timestamp| {
        if current.kind() == state { *since } else { at }
    };
    match event {
        SourceConnectionEvent::Authorized { at }
        | SourceConnectionEvent::CheckPassed { at }
        | SourceConnectionEvent::ResumeRequested { at } => SourceConnection::Healthy {
            since: kept_since(S::Healthy, *at),
        },
        SourceConnectionEvent::AuthLost { problem, at } => SourceConnection::NeedsAuth {
            problem: *problem,
            since: kept_since(S::NeedsAuth, *at),
        },
        SourceConnectionEvent::CheckFailed { fault, at } => SourceConnection::Degraded {
            fault: *fault,
            failures: match current {
                SourceConnection::Degraded { failures, .. } => failures.saturating_add(1),
                SourceConnection::NeedsAuth { .. }
                | SourceConnection::Healthy { .. }
                | SourceConnection::Paused { .. } => 1,
            },
            since: kept_since(S::Degraded, *at),
        },
        SourceConnectionEvent::PauseRequested { at } => SourceConnection::Paused {
            since: kept_since(S::Paused, *at),
        },
    }
}
