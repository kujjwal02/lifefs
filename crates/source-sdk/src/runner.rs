//! One pull of one source connection: load its state and cursor, pull, write what the sink holds,
//! and store the next state. The server scheduler and the CLI both run it.

use std::future::Future;

use jiff::Timestamp;
use lifefs_core::connection::step;
use lifefs_core::{SourceConnection, SourceConnectionEvent, SourceKind};

use crate::connection::{NextPull, next_pull};
use crate::observation::{ObservationSink, SourceObservation};
use crate::source::{Backlog, PullOutcome, Source, SourceError};

/// One connection: a source kind and, for sources with accounts, the account. Single-instance
/// sources use an empty account.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionKey {
    pub kind: SourceKind,
    pub account: String,
}

/// A connection as the store keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredConnection {
    pub state: SourceConnection,
    /// The source's cursor as JSON. `None` before the first finished pull.
    pub cursor: Option<serde_json::Value>,
    /// When the last pull started. `None` before the first one.
    pub last_attempt_at: Option<Timestamp>,
    /// When a pull last finished. `None` before the first one.
    pub last_success_at: Option<Timestamp>,
}

impl StoredConnection {
    /// A connection seen for the first time at `now`: healthy, with no cursor, due at once.
    #[must_use]
    pub const fn new(now: Timestamp) -> Self {
        Self {
            state: SourceConnection::Healthy { since: now },
            cursor: None,
            last_attempt_at: None,
            last_success_at: None,
        }
    }

    /// Whether the scheduler should pull it at `now`.
    #[must_use]
    pub fn is_due(&self, now: Timestamp) -> bool {
        match (next_pull(&self.state), self.last_attempt_at) {
            (NextPull::AfterSignIn | NextPull::AfterResume, _) => false,
            (NextPull::After(_), None) => true,
            (NextPull::After(wait), Some(attempt)) => {
                now.duration_since(attempt).unsigned_abs() >= wait || now < attempt
            }
        }
    }
}

/// What the store did with one observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationOutcome {
    Inserted,
    Unchanged,
    /// Other bytes are stored under the key. The stored row stays.
    Conflict,
}

/// What a source run needs from storage. `lifefs-store` implements it over Postgres.
pub trait SourceRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn connection(
        &self,
        key: &ConnectionKey,
    ) -> impl Future<Output = Result<Option<StoredConnection>, Self::Error>> + Send;

    fn put_connection(
        &self,
        key: &ConnectionKey,
        connection: &StoredConnection,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Writes the connection's state and nothing else, so a cursor or pull time written by a
    /// pull or a reader in between stays. Adds the connection, with no cursor, when it is new.
    fn set_state(
        &self,
        key: &ConnectionKey,
        state: SourceConnection,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Every stored connection, ordered by kind and account.
    fn connections(
        &self,
    ) -> impl Future<Output = Result<Vec<(ConnectionKey, StoredConnection)>, Self::Error>> + Send;

    /// Writes one observation, idempotently by `(kind, external_id)` and content hash.
    fn put_observation(
        &self,
        kind: SourceKind,
        observation: &SourceObservation,
    ) -> impl Future<Output = Result<ObservationOutcome, Self::Error>> + Send;
}

/// How many observations a pull wrote, by outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteCounts {
    pub inserted: u32,
    pub unchanged: u32,
    pub conflicts: u32,
}

/// What one [`pull_once`] did.
#[derive(Debug)]
pub enum PullReport {
    /// The connection needs a sign-in or is paused, so nothing ran.
    Skipped { state: SourceConnection },
    Pulled {
        state: SourceConnection,
        counts: WriteCounts,
        backlog: Backlog,
    },
    /// The source refused the cursor. It is dropped; the next pull starts over.
    CursorDropped {
        state: SourceConnection,
        counts: WriteCounts,
    },
    Failed {
        state: SourceConnection,
        counts: WriteCounts,
        error: SourceError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RunError<E: std::error::Error + 'static> {
    #[error(transparent)]
    Repository(E),
    #[error("the source cursor does not encode as JSON: {0}")]
    CursorEncode(serde_json::Error),
}

/// Runs one pull of `source` for `account` (empty for single-instance sources), at `now`.
///
/// # Errors
/// [`RunError`] when storage fails. A source failure is not an error here: it is recorded on the
/// connection and returned as [`PullReport::Failed`].
pub async fn pull_once<S: Source, R: SourceRepository>(
    source: &S,
    account: &str,
    repository: &R,
    now: Timestamp,
) -> Result<PullReport, RunError<R::Error>> {
    let key = &ConnectionKey {
        kind: S::KIND,
        account: account.to_owned(),
    };
    let mut stored = repository
        .connection(key)
        .await
        .map_err(RunError::Repository)?
        .unwrap_or_else(|| StoredConnection::new(now));
    match stored.state {
        SourceConnection::NeedsAuth { .. } | SourceConnection::Paused { .. } => {
            return Ok(PullReport::Skipped {
                state: stored.state,
            });
        }
        SourceConnection::Healthy { .. } | SourceConnection::Degraded { .. } => {}
    }
    // A cursor this code cannot read, after a change to its shape, starts the source over.
    // Pulling again is safe: the same observation again is a no-op.
    let cursor = stored
        .cursor
        .clone()
        .and_then(|cursor| serde_json::from_value(cursor).ok());
    let mut sink = ObservationSink::default();
    let pulled = source.pull(cursor, &mut sink).await;
    let counts = write_all(repository, S::KIND, &mut sink).await?;
    let report = apply_outcome(&mut stored, pulled, counts, now)?;
    repository
        .put_connection(key, &stored)
        .await
        .map_err(RunError::Repository)?;
    Ok(report)
}

/// Records the pull's outcome on `stored` and says what happened.
fn apply_outcome<C: serde::Serialize, E: std::error::Error + 'static>(
    stored: &mut StoredConnection,
    pulled: Result<PullOutcome<C>, SourceError>,
    counts: WriteCounts,
    now: Timestamp,
) -> Result<PullReport, RunError<E>> {
    stored.last_attempt_at = Some(now);
    match pulled {
        Ok(outcome) => {
            stored.state = moved(
                stored.state,
                &SourceConnectionEvent::CheckPassed { at: now },
            );
            stored.cursor =
                Some(serde_json::to_value(outcome.cursor).map_err(RunError::CursorEncode)?);
            stored.last_success_at = Some(now);
            Ok(PullReport::Pulled {
                state: stored.state,
                counts,
                backlog: outcome.backlog,
            })
        }
        Err(SourceError::CursorExpired) => {
            stored.cursor = None;
            // Due again at once: the restart is part of this pull, not a failure.
            stored.last_attempt_at = None;
            Ok(PullReport::CursorDropped {
                state: stored.state,
                counts,
            })
        }
        Err(error @ SourceError::NeedsAuth { problem }) => {
            let event = SourceConnectionEvent::AuthLost { problem, at: now };
            stored.state = moved(stored.state, &event);
            Ok(PullReport::Failed {
                state: stored.state,
                counts,
                error,
            })
        }
        Err(error @ SourceError::Fault { fault, .. }) => {
            let event = SourceConnectionEvent::CheckFailed { fault, at: now };
            stored.state = moved(stored.state, &event);
            Ok(PullReport::Failed {
                state: stored.state,
                counts,
                error,
            })
        }
    }
}

/// Applies `event` to the stored connection's state, such as a sign-in or a pause, and returns
/// the new state. Only the state is written: the cursor belongs to the pull or the reader. A
/// connection seen for the first time starts healthy at the event's time.
///
/// # Errors
/// The repository's error.
pub async fn record<R: SourceRepository>(
    repository: &R,
    key: &ConnectionKey,
    event: &SourceConnectionEvent,
) -> Result<SourceConnection, R::Error> {
    let current = repository.connection(key).await?.map_or_else(
        || StoredConnection::new(event_at(event)).state,
        |stored| stored.state,
    );
    let next = moved(current, event);
    repository.set_state(key, next).await?;
    Ok(next)
}

/// The state after `event`, or `current` when the lifecycle refuses the move: a pull result
/// that lands after a pause, or a fault while a sign-in is missing, changes nothing.
fn moved(current: SourceConnection, event: &SourceConnectionEvent) -> SourceConnection {
    step(&current, event).unwrap_or(current)
}

const fn event_at(event: &SourceConnectionEvent) -> Timestamp {
    match event {
        SourceConnectionEvent::Authorized { at }
        | SourceConnectionEvent::AuthLost { at, .. }
        | SourceConnectionEvent::CheckPassed { at }
        | SourceConnectionEvent::CheckFailed { at, .. }
        | SourceConnectionEvent::PauseRequested { at }
        | SourceConnectionEvent::ResumeRequested { at } => *at,
    }
}

async fn write_all<R: SourceRepository>(
    repository: &R,
    kind: SourceKind,
    sink: &mut ObservationSink,
) -> Result<WriteCounts, RunError<R::Error>> {
    let mut counts = WriteCounts::default();
    for observation in sink.drain() {
        let outcome = repository
            .put_observation(kind, &observation)
            .await
            .map_err(RunError::Repository)?;
        let count = match outcome {
            ObservationOutcome::Inserted => &mut counts.inserted,
            ObservationOutcome::Unchanged => &mut counts.unchanged,
            ObservationOutcome::Conflict => &mut counts.conflicts,
        };
        *count = count.saturating_add(1);
    }
    Ok(counts)
}
