//! The one write of a job's state: `step` gives the next state, and the change goes into the
//! queue row and into `call_media_job_transitions` in the caller's transaction. The table is the
//! job's history for `lifefs-jobs history`; nothing decides from it.

use jiff::Timestamp;
use rusqlite::{Connection, params};

use crate::error::DesktopJobError;
use crate::job::{DesktopJob, DesktopJobEvent, DesktopJobId};
use crate::job_transitions::step;
use crate::queue::{DesktopJobQueue, state_json};

/// One stored state change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTransition {
    /// As stored: a newer build may have written a name this build does not know.
    pub from_state: String,
    pub event: String,
    pub to_state: String,
    pub at: Timestamp,
}

/// Steps the job from `current` with `event`, stores the state `step` returns and the change,
/// and returns the new state.
///
/// # Errors
///
/// Returns `InvalidStep` when the event cannot happen in `current`, or the database error.
pub(crate) fn store_step(
    connection: &Connection,
    job_id: DesktopJobId,
    current: &DesktopJob,
    event: DesktopJobEvent,
) -> Result<DesktopJob, DesktopJobError> {
    let next = step(current, event)?;
    let now = Timestamp::now().to_string();
    connection.execute(
        "UPDATE call_media_jobs SET state = ?2, updated_at = ?3 WHERE id = ?1",
        params![job_id, state_json(&next)?, now],
    )?;
    connection.execute(
        "INSERT INTO call_media_job_transitions (job_id, from_state, event, to_state, at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![job_id, current.name(), event.name(), next.name(), now],
    )?;
    Ok(next)
}

impl DesktopJobQueue {
    /// Every stored state change of the job `job_id`, oldest first.
    ///
    /// # Errors
    ///
    /// Returns the database error, with a conversion failure for a time that does not parse.
    pub fn job_history(&self, job_id: DesktopJobId) -> Result<Vec<JobTransition>, DesktopJobError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT from_state, event, to_state, at FROM call_media_job_transitions
             WHERE job_id = ?1 ORDER BY id",
        )?;
        let transitions = statement
            .query_map(params![job_id], |row| {
                Ok(JobTransition {
                    from_state: row.get(0)?,
                    event: row.get(1)?,
                    to_state: row.get(2)?,
                    at: row.get::<_, String>(3)?.parse().map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(transitions)
    }
}
