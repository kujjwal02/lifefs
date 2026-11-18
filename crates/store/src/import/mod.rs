//! What an importer of another app's history needs to write the store's own tables inside its
//! own transaction. The importer crate owns the queries on its import tables; these functions
//! apply the store's rules to the shared ones (observations, meetings, jobs).

use jiff::Timestamp;
use lifefs_core::{JobKind, JobProgress, MeetingId};
use sqlx::{PgConnection, Postgres, Transaction};
use time::OffsetDateTime;

use crate::jobs::row::{ImportedJobRow, insert_imported};
use crate::{Result, Store, clock, observations};

/// A job whose state another app reached. It is stored as it is, with no transition rows.
#[derive(Debug, Clone, Copy)]
pub struct ImportedJob<'a> {
    pub meeting: MeetingId,
    pub kind: JobKind,
    pub progress: &'a JobProgress,
}

impl Store {
    /// Opens the transaction one import batch writes in.
    ///
    /// # Errors
    /// Returns [`crate::Error::Database`] when no connection is free.
    pub async fn begin_import(&self) -> Result<Transaction<'static, Postgres>> {
        Ok(self.pool.begin().await?)
    }
}

/// Inserts imported jobs in one statement. An existing (meeting, step) job is left as it is.
///
/// # Errors
/// Returns an error when a count is out of range or the statement fails.
pub async fn insert_imported_jobs(
    connection: &mut PgConnection,
    jobs: &[ImportedJob<'_>],
) -> Result<()> {
    let rows: Vec<ImportedJobRow<'_>> = jobs
        .iter()
        .map(|job| ImportedJobRow {
            meeting: job.meeting,
            kind: job.kind,
            progress: job.progress,
        })
        .collect();
    insert_imported(connection, &rows).await
}

/// Checks an external id or stream key against the bounds the store keeps.
///
/// # Errors
/// Returns [`crate::Error::Invalid`] naming `field` when the key is empty or too long.
pub fn check_key(key: &str, field: &'static str) -> Result<()> {
    observations::check_key(key, field)
}

/// The text the search index holds for an observation body.
#[must_use]
pub fn search_text(body: &serde_json::Value) -> String {
    observations::search_text(body)
}

/// A timestamp as the column type the store binds.
///
/// # Errors
/// Returns [`crate::Error::TimeRange`] naming `field` when Postgres cannot hold `at`.
pub fn to_db(at: Timestamp, field: &'static str) -> Result<OffsetDateTime> {
    clock::to_db(at, field)
}
