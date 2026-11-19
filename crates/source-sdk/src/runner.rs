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

/// What a pull does to the stored cursor.
#[derive(Debug, Clone, PartialEq)]
pub enum CursorChange {
    Keep,
    Set(serde_json::Value),
    Clear,
}

/// What a finished pull writes. The pull never writes a state: it names the event, and the
/// store steps the state it finds, so a pause or sign-in that landed meanwhile holds.
#[derive(Debug, Clone, PartialEq)]
pub struct PullRecord {
    /// When the pull ran. Also the start time of a connection that does not exist yet.
    pub at: Timestamp,
    /// `None` when the pull is not a check result, such as a dropped cursor.
    pub event: Option<SourceConnectionEvent>,
    pub cursor: CursorChange,
    /// Written as given: `None` makes the connection due at once.
    pub last_attempt_at: Option<Timestamp>,
    /// `None` keeps the stored time.
    pub last_success_at: Option<Timestamp>,
}

/// What a source run needs from storage. `lifefs-store` implements it over Postgres.
pub trait SourceRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn connection(
        &self,
        key: &ConnectionKey,
    ) -> impl Future<Output = Result<Option<StoredConnection>, Self::Error>> + Send;

    /// Applies `event` to the stored state inside one transaction that locks the row, so the
    /// step runs over the newest state and a concurrent change cannot be overwritten. A move the
    /// lifecycle refuses changes nothing. A connection seen for the first time starts healthy at
    /// the event's time. Returns the state after the event.
    fn apply_event(
        &self,
        key: &ConnectionKey,
        event: &SourceConnectionEvent,
    ) -> impl Future<Output = Result<SourceConnection, Self::Error>> + Send;

    /// Records a finished pull as [`apply_event`](Self::apply_event) does, and writes the pull's
    /// own fields (cursor and times) in the same transaction. Returns the state after the event.
    fn record_pull(
        &self,
        key: &ConnectionKey,
        pull: &PullRecord,
    ) -> impl Future<Output = Result<SourceConnection, Self::Error>> + Send;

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
    let stored = repository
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
        .and_then(|cursor| serde_json::from_value(cursor).ok());
    let mut sink = ObservationSink::default();
    let pulled = source.pull(cursor, &mut sink).await;
    let counts = write_all(repository, S::KIND, &mut sink).await?;
    let (pull, ending) = pull_record(pulled, now)?;
    // The state comes from the store's locked row, not from the read above: a pause or sign-in
    // during the pull holds.
    let state = repository
        .record_pull(key, &pull)
        .await
        .map_err(RunError::Repository)?;
    Ok(ending.report(state, counts))
}

/// How a pull ended, before the stored state is known.
enum PullEnding {
    Pulled(Backlog),
    CursorDropped,
    Failed(SourceError),
}

impl PullEnding {
    fn report(self, state: SourceConnection, counts: WriteCounts) -> PullReport {
        match self {
            PullEnding::Pulled(backlog) => PullReport::Pulled {
                state,
                counts,
                backlog,
            },
            PullEnding::CursorDropped => PullReport::CursorDropped { state, counts },
            PullEnding::Failed(error) => PullReport::Failed {
                state,
                counts,
                error,
            },
        }
    }
}

/// What the pull writes, and how it ended.
fn pull_record<C: serde::Serialize, E: std::error::Error + 'static>(
    pulled: Result<PullOutcome<C>, SourceError>,
    now: Timestamp,
) -> Result<(PullRecord, PullEnding), RunError<E>> {
    let attempted = PullRecord {
        at: now,
        event: None,
        cursor: CursorChange::Keep,
        last_attempt_at: Some(now),
        last_success_at: None,
    };
    Ok(match pulled {
        Ok(outcome) => (
            PullRecord {
                event: Some(SourceConnectionEvent::CheckPassed { at: now }),
                cursor: CursorChange::Set(
                    serde_json::to_value(outcome.cursor).map_err(RunError::CursorEncode)?,
                ),
                last_success_at: Some(now),
                ..attempted
            },
            PullEnding::Pulled(outcome.backlog),
        ),
        Err(SourceError::CursorExpired) => (
            // Due again at once: the restart is part of this pull, not a failure.
            PullRecord {
                cursor: CursorChange::Clear,
                last_attempt_at: None,
                ..attempted
            },
            PullEnding::CursorDropped,
        ),
        Err(error @ SourceError::NeedsAuth { problem }) => (
            PullRecord {
                event: Some(SourceConnectionEvent::AuthLost { problem, at: now }),
                ..attempted
            },
            PullEnding::Failed(error),
        ),
        Err(error @ SourceError::Fault { fault, .. }) => (
            PullRecord {
                event: Some(SourceConnectionEvent::CheckFailed { fault, at: now }),
                ..attempted
            },
            PullEnding::Failed(error),
        ),
    })
}

/// Applies `event` to the stored connection's state, such as a sign-in or a pause, and returns
/// the new state. Only the state is written: the cursor belongs to the pull or the reader.
///
/// # Errors
/// The repository's error.
pub async fn record<R: SourceRepository>(
    repository: &R,
    key: &ConnectionKey,
    event: &SourceConnectionEvent,
) -> Result<SourceConnection, R::Error> {
    repository.apply_event(key, event).await
}

/// The state after `event`, or `current` when the lifecycle refuses the move: a pull result
/// that lands after a pause, or a fault while a sign-in is missing, changes nothing. Stores call
/// it on the row they hold locked.
#[must_use]
pub fn moved(current: SourceConnection, event: &SourceConnectionEvent) -> SourceConnection {
    step(&current, event).unwrap_or(current)
}

/// The time an event happened.
#[must_use]
pub const fn event_at(event: &SourceConnectionEvent) -> Timestamp {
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
