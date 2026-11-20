//! The app's read of the queue. It writes nothing: an unreadable row is listed as such. The
//! host leaves that row as it is, for a build that reads it.

use std::path::PathBuf;

use crate::error::DesktopJobError;
use crate::job::DesktopJob;
use crate::queue::{DesktopJobQueue, parse_state};

/// One job as the app lists it.
#[derive(Debug, Clone)]
pub struct ListedJob {
    pub job_id: i64,
    /// As stored. A row whose key does not parse is listed too.
    pub call_key: String,
    pub folder: PathBuf,
    pub state: ListedState,
    /// UTC time of the state's last change, as RFC 3339 text.
    pub updated_at: String,
}

/// The state of a listed job.
#[derive(Debug, Clone)]
pub enum ListedState {
    Readable(DesktopJob),
    /// This build cannot read the stored state, as after a downgrade. The host fails the job at
    /// its next claim pass.
    Unreadable,
}

impl DesktopJobQueue {
    /// Every job, oldest first, for the app's job list.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn list_jobs(&self) -> Result<Vec<ListedJob>, DesktopJobError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT id, call_key, folder, state, updated_at FROM call_media_jobs ORDER BY id",
        )?;
        let jobs = statement
            .query_map([], |row| {
                let job_id = row.get::<_, i64>(0)?;
                let state_text = row.get::<_, String>(3)?;
                Ok(ListedJob {
                    job_id,
                    call_key: row.get(1)?,
                    folder: PathBuf::from(row.get::<_, String>(2)?),
                    state: parse_state(job_id, &state_text)
                        .map_or(ListedState::Unreadable, ListedState::Readable),
                    updated_at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(jobs)
    }
}
