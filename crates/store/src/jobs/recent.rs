//! The job listing the dev inspector reads: newest change first, so a long history never hides
//! the jobs that just moved.

use lifefs_core::{ClosedSet as _, JobKind, JobState};
use sqlx::PgConnection;

use super::{JobFilter, JobSummary, MAX_LIST_LIMIT, select_jobs, summary};
use crate::{Error, Result, Store};

impl Store {
    /// Jobs matching `filter`, newest change first. [`Store::list_jobs`] lists oldest first.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for a limit outside 1 to 1000, [`Error::Database`] or a
    /// stored-value error.
    pub async fn list_recent_jobs(&self, filter: JobFilter) -> Result<Vec<JobSummary>> {
        let mut connection = self.pool.acquire().await?;
        list_recent_jobs_in(&mut connection, filter).await
    }
}

/// [`Store::list_recent_jobs`] on a connection the caller holds, so one transaction can read it
/// beside other tables.
pub(crate) async fn list_recent_jobs_in(
    connection: &mut PgConnection,
    filter: JobFilter,
) -> Result<Vec<JobSummary>> {
    if filter.limit == 0 || filter.limit > MAX_LIST_LIMIT {
        return Err(Error::Invalid {
            field: "limit",
            reason: "outside 1 to 1000",
        });
    }
    let rows = select_jobs!(
        "WHERE ($1::text IS NULL OR state = $1) AND ($2::text IS NULL OR kind = $2)
         ORDER BY updated_at DESC, id DESC LIMIT $3",
        filter.state.map(JobState::as_str),
        filter.kind.map(JobKind::as_str),
        i64::from(filter.limit),
    )
    .fetch_all(&mut *connection)
    .await?;
    rows.iter().map(summary).collect()
}
