//! The one write of a job's state: `step` gives the next state, and the change goes into the
//! queue row and into `call_media_job_transitions` in the caller's transaction. The table is the
//! job's history for `lifefs-jobs history`; nothing decides from it. The error behind a failure
//! is in the host's log, under the same `job.id`.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::CallKey;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};

use crate::error::DesktopJobError;
use crate::job::{DesktopJob, DesktopJobEvent, DesktopJobId};
use crate::job_transitions::step;
use crate::queue::state_json;

/// The `from_state` of a job's first line.
const NO_STATE: &str = "none";

/// One stored state change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTransition {
    /// The state's name. A newer build may have written a name this build does not know.
    pub from_state: String,
    pub event: String,
    /// The stored state as JSON, with its step, failure or owner action.
    pub to_state: String,
    pub at: Timestamp,
}

/// How a row came into the queue, as its first history line names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewJob {
    /// The app queued a finished call folder.
    Enqueued,
    /// The purge closed a folder the queue never held.
    ClosedForPurge,
}

impl NewJob {
    const fn name(self) -> &'static str {
        match self {
            Self::Enqueued => "enqueued",
            Self::ClosedForPurge => "closed_for_purge",
        }
    }
}

/// Inserts a job in `state` and its first history line. A folder the queue holds already, in
/// any state, stays as it is.
///
/// # Errors
///
/// Returns the database error.
pub(crate) fn store_new_job(
    connection: &Connection,
    call_key: &CallKey,
    folder_text: &str,
    state: &DesktopJob,
    origin: NewJob,
) -> Result<(), DesktopJobError> {
    let now = Timestamp::now().to_string();
    let state_text = state_json(state)?;
    let inserted = connection.execute(
        "INSERT INTO call_media_jobs (call_key, folder, state, enqueued_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT (folder) DO NOTHING",
        params![call_key.as_str(), folder_text, state_text, now],
    )?;
    if inserted == 1 {
        connection.execute(
            "INSERT INTO call_media_job_transitions (job_id, from_state, event, to_state, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                connection.last_insert_rowid(),
                NO_STATE,
                origin.name(),
                state_text,
                now
            ],
        )?;
    }
    Ok(())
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
    let next_text = state_json(&next)?;
    connection.execute(
        "UPDATE call_media_jobs SET state = ?2, updated_at = ?3 WHERE id = ?1",
        params![job_id, next_text, now],
    )?;
    connection.execute(
        "INSERT INTO call_media_job_transitions (job_id, from_state, event, to_state, at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![job_id, current.name(), event.name(), next_text, now],
    )?;
    Ok(next)
}

/// Every stored state change of the job `job_id` in the queue file `queue_file`, oldest first.
/// The file is opened read-only, so a wrong path creates nothing.
///
/// # Errors
///
/// Returns `UnknownJob` when the queue holds no such job, or the database error, with a
/// conversion failure for a time that does not parse.
pub fn read_job_history(
    queue_file: &Path,
    job_id: DesktopJobId,
) -> Result<Vec<JobTransition>, DesktopJobError> {
    let connection = Connection::open_with_flags(queue_file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let known = connection
        .query_row(
            "SELECT 1 FROM call_media_jobs WHERE id = ?1",
            params![job_id],
            |_| Ok(()),
        )
        .optional()?;
    if known.is_none() {
        return Err(DesktopJobError::UnknownJob { job_id });
    }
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
