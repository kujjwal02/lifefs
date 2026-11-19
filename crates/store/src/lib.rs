//! The Postgres layer: observations, the call book, meetings, jobs with fenced leases, source
//! connections, API tokens and full-text search. The migrations also hold the settings, secrets
//! and import tables. The `SettingsRepository` impl lives in this crate; each importer writes
//! through [`import`].
//!
//! Every query is checked against the schema at compile time (`sqlx::query!`, offline cache in
//! `.sqlx/`). Times cross this crate's edge as `jiff::Timestamp` and are stored as `timestamptz`
//! in UTC. Error messages never hold stored content.

mod access;
mod calls;
mod clock;
mod error;
mod extractions;
pub mod import;
mod jobs;
mod journey;
mod meeting_pipeline;
mod meetings;
mod observations;
mod reader_state;
mod search;
mod settings;
mod sources;
mod token;

use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

pub use access::{
    ActiveToken, IssuedToken, NewToken, Revocation, TokenGrant, TokenListing, TokenStatus,
};
pub use calls::{CallIntake, CallLine, CallRecord, CallTransitionRecord, NoteProgress, RecentCall};
pub use error::{Error, Result};
pub use extractions::{ExtractionBody, ExtractionRecord, NewExtraction};
pub use jobs::{ControlEvent, JobChange, JobFilter, JobLease, JobSummary, JobTransition};
pub use journey::{JobJourney, Journey, JourneySubject, MeetingRecord, SourceObservations};
pub use meeting_pipeline::{
    Advance, CalendarMatchRecord, InputObservation, MeetingHold, NewNoteWrite, NewTranscript,
    NoMatchReason, NoteState, NoteStatus, NoteWriteOutcome, Resubmit, StoredNoteProjection,
    StoredTranscript, Submission, TranscriptVerdict, WhenDone,
};
pub use meetings::NewMeeting;
pub use observations::{NewObservation, ObservationWrite};
pub use reader_state::ObservationStats;
pub use search::{SearchHit, SearchQuery, SearchTarget};
pub use sources::StoredObservation;
pub use token::{MintError, MintedToken, SecretHash, TOKEN_PREFIX};

/// How long a caller waits for a free connection before the call fails.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);
/// Sized for a database one WAN round trip away (about 200 ms over the dev SSH tunnel): a
/// connection then serves about 5 statements a second, and a burst of 65 inspector requests
/// must clear inside `ACQUIRE_TIMEOUT`.
const MAX_CONNECTIONS: u32 = 24;
/// A connection idle this long is pinged before use, so a dropped tunnel fails the ping instead
/// of the caller's query. A busier connection skips the ping: it would double each one-statement
/// call's round trips.
const PING_AFTER_IDLE: Duration = Duration::from_secs(30);

/// A row write that is a no-op when the row exists: re-running an import adds nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded<T> {
    Inserted(T),
    Existing(T),
}

/// A pool of Postgres connections. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    /// Connects to `database_url`. Does not migrate.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when no connection can be opened.
    pub async fn connect(database_url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .test_before_acquire(false)
            .before_acquire(|connection, meta| {
                Box::pin(async move {
                    if meta.idle_for < PING_AFTER_IDLE {
                        return Ok(true);
                    }
                    // A failed ping drops the connection; the pool opens a fresh one.
                    Ok(sqlx::Connection::ping(connection).await.is_ok())
                })
            })
            .connect(database_url)
            .await?;
        Ok(Self { pool })
    }

    /// Applies every migration in `crates/store/migrations` that the database lacks.
    ///
    /// # Errors
    /// Returns [`Error::Migrate`] when a migration fails or an applied one changed.
    pub async fn migrate(&self) -> Result<()> {
        sqlx::migrate!().run(&self.pool).await?;
        Ok(())
    }

    /// One `SELECT 1` round trip: whether the database answers.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when no connection is free or the query fails.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query_scalar!("SELECT 1 AS answer")
            .fetch_one(&self.pool)
            .await?;
        Ok(())
    }
}
