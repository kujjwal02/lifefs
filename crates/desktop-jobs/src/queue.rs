//! The SQLite file that holds the desktop jobs. The app enqueues from its own process and the
//! host claims from another, so every write takes the database lock up front.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::CallKey;
use rusqlite::{Connection, TransactionBehavior, params};

use crate::error::DesktopJobError;
use crate::job::{DesktopJob, DesktopJobEvent, JobFailure, step};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS call_media_jobs (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    call_key     TEXT NOT NULL,
    folder       TEXT NOT NULL UNIQUE,
    state        TEXT NOT NULL,
    enqueued_at  TEXT NOT NULL,
    updated_at   TEXT NOT NULL
);
";

/// A job the host holds, in `DesktopJob::Running`.
#[derive(Debug, Clone)]
pub struct ClaimedJob {
    pub job_id: i64,
    pub call_key: CallKey,
    pub folder: PathBuf,
}

/// One job as the app lists it.
#[derive(Debug, Clone)]
pub struct ListedJob {
    pub job_id: i64,
    /// As stored. A row whose key does not parse is listed too, in `Failed`.
    pub call_key: String,
    pub folder: PathBuf,
    pub state: DesktopJob,
    /// UTC time of the state's last change, as RFC 3339 text.
    pub updated_at: String,
}

/// The queue file. Safe to share between threads.
pub struct DesktopJobQueue {
    connection: Mutex<Connection>,
}

impl DesktopJobQueue {
    /// Opens the file, creating it and its folder when absent.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CreateFolder` when the folder cannot be made.
    pub fn open(path: &Path) -> Result<Self, DesktopJobError> {
        if let Some(folder) = path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
        {
            std::fs::create_dir_all(folder).map_err(|source| DesktopJobError::CreateFolder {
                path: folder.to_path_buf(),
                source,
            })?;
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.execute_batch(SCHEMA)?;
        connection.execute_batch(crate::receipt_store::RECEIPT_SCHEMA)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Queues the speech-to-text job of one finished call folder. A folder already queued, in
    /// any state, stays as it is.
    ///
    /// # Errors
    ///
    /// Returns `FolderNotUtf8`, or the database error.
    pub fn enqueue_call_media(
        &self,
        call_key: &CallKey,
        folder: &Path,
    ) -> Result<(), DesktopJobError> {
        let folder_text = folder
            .to_str()
            .ok_or_else(|| DesktopJobError::FolderNotUtf8 {
                path: folder.to_path_buf(),
            })?;
        let state = state_json(&DesktopJob::Queued {
            interrupted_runs: 0,
        })?;
        let now = Timestamp::now().to_string();
        self.lock().execute(
            "INSERT INTO call_media_jobs (call_key, folder, state, enqueued_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (folder) DO NOTHING",
            params![call_key.as_str(), folder_text, state, now],
        )?;
        Ok(())
    }

    /// Queues again every job a dead host left running, and fails a job whose run died with
    /// its host three times. The host calls it once at start. Returns how many it found.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub fn requeue_interrupted(&self) -> Result<u64, DesktopJobError> {
        let mut requeued = 0;
        self.for_each_state(|current| match current {
            DesktopJob::Running { .. } => {
                requeued += 1;
                Ok(Some(step(current, DesktopJobEvent::HostRestarted)?))
            }
            DesktopJob::Queued { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::Done
            | DesktopJob::Failed { .. } => Ok(None),
        })?;
        Ok(requeued)
    }

    /// Queues again every job that failed because the speech model was not installed. The host
    /// calls it once the model is on disk.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub fn requeue_waiting_for_model(&self) -> Result<(), DesktopJobError> {
        self.for_each_state(|current| match current {
            DesktopJob::Failed {
                failure: JobFailure::ModelNotInstalled,
            } => Ok(Some(step(current, DesktopJobEvent::ModelInstalled)?)),
            DesktopJob::Failed {
                failure: JobFailure::Refused | JobFailure::Local | JobFailure::RetriesSpent,
            }
            | DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::Done => Ok(None),
        })
    }

    /// Queues the failed job of `folder` again, at the user's request. A job in another state,
    /// or a folder never queued, stays as it is.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn requeue_failed(&self, folder: &Path) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in read_rows(&transaction)? {
            if Path::new(&row.folder) != folder {
                continue;
            }
            match &row.state {
                DesktopJob::Failed { .. } => {
                    let next = step(&row.state, DesktopJobEvent::RequeueRequested)?;
                    write_state(&transaction, row.job_id, &next)?;
                }
                DesktopJob::Queued { .. }
                | DesktopJob::Running { .. }
                | DesktopJob::WaitingRetry { .. }
                | DesktopJob::Done => {}
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Takes the oldest job that is due at `now` and marks it running. `None` when none is due.
    /// A due row whose call key does not parse is failed and passed over.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn claim_due(&self, now: Timestamp) -> Result<Option<ClaimedJob>, DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = read_rows(&transaction)?;
        for row in rows {
            let event = match &row.state {
                DesktopJob::Queued { .. } => DesktopJobEvent::Claimed,
                DesktopJob::WaitingRetry { due_at, .. } if *due_at <= now => {
                    DesktopJobEvent::RetryDue
                }
                DesktopJob::WaitingRetry { .. }
                | DesktopJob::Running { .. }
                | DesktopJob::Done
                | DesktopJob::Failed { .. } => continue,
            };
            // Parsed before the row is marked running: a row that can never run must not be
            // claimed again by every later pass.
            let Ok(call_key) = CallKey::parse(&row.call_key) else {
                tracing::warn!(
                    job.id = row.job_id,
                    "a job row holds an unreadable call key"
                );
                let failed = step(&row.state, DesktopJobEvent::RowUnreadable)?;
                write_state(&transaction, row.job_id, &failed)?;
                continue;
            };
            let next = step(&row.state, event)?;
            write_state(&transaction, row.job_id, &next)?;
            transaction.commit()?;
            return Ok(Some(ClaimedJob {
                job_id: row.job_id,
                call_key,
                folder: PathBuf::from(row.folder),
            }));
        }
        // Keeps the rows failed above.
        transaction.commit()?;
        Ok(None)
    }

    /// Applies `event` to the job and stores the state `step` returns.
    ///
    /// # Errors
    ///
    /// Returns `InvalidStep` when the event cannot happen in the stored state, or the database
    /// error.
    pub fn apply(
        &self,
        job_id: i64,
        event: DesktopJobEvent,
    ) -> Result<DesktopJob, DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let text: String = transaction.query_row(
            "SELECT state FROM call_media_jobs WHERE id = ?1",
            params![job_id],
            |row| row.get(0),
        )?;
        let current = parse_state(job_id, &text)?;
        let next = step(&current, event)?;
        write_state(&transaction, job_id, &next)?;
        transaction.commit()?;
        Ok(next)
    }

    /// The state of the job for `folder`. `None` when the folder was never queued.
    ///
    /// # Errors
    ///
    /// Returns the database error or `UnreadableState`.
    pub fn state_of(&self, folder: &Path) -> Result<Option<DesktopJob>, DesktopJobError> {
        let connection = self.lock();
        let rows = read_rows(&connection)?;
        Ok(rows
            .into_iter()
            .find(|row| Path::new(&row.folder) == folder)
            .map(|row| row.state))
    }

    /// Every job, oldest first, for the app's job list.
    ///
    /// # Errors
    ///
    /// Returns the database error or `UnreadableState`.
    pub fn list_jobs(&self) -> Result<Vec<ListedJob>, DesktopJobError> {
        let connection = self.lock();
        Ok(read_rows(&connection)?
            .into_iter()
            .map(|row| ListedJob {
                job_id: row.job_id,
                call_key: row.call_key,
                folder: PathBuf::from(row.folder),
                state: row.state,
                updated_at: row.updated_at,
            })
            .collect())
    }

    fn for_each_state(
        &self,
        mut next_state: impl FnMut(&DesktopJob) -> Result<Option<DesktopJob>, DesktopJobError>,
    ) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in read_rows(&transaction)? {
            if let Some(next) = next_state(&row.state)? {
                write_state(&transaction, row.job_id, &next)?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic while the lock was held left no half-written row: every write is one
        // transaction.
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

struct JobRow {
    job_id: i64,
    call_key: String,
    folder: String,
    state: DesktopJob,
    updated_at: String,
}

/// Every row whose state this build can read. A row whose state it cannot read has no state to
/// step from, so it is written as `Failed { Local }` here and left out: one bad row must not
/// stop every claim.
fn read_rows(connection: &Connection) -> Result<Vec<JobRow>, DesktopJobError> {
    let mut statement = connection.prepare(
        "SELECT id, call_key, folder, state, updated_at FROM call_media_jobs ORDER BY id",
    )?;
    let raw_rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut rows = Vec::with_capacity(raw_rows.len());
    for (job_id, call_key, folder, state_text, updated_at) in raw_rows {
        if let Ok(state) = parse_state(job_id, &state_text) {
            rows.push(JobRow {
                job_id,
                call_key,
                folder,
                state,
                updated_at,
            });
        } else {
            tracing::warn!(job.id = job_id, "a job row holds an unreadable state");
            write_state(
                connection,
                job_id,
                &DesktopJob::Failed {
                    failure: JobFailure::Local,
                },
            )?;
        }
    }
    Ok(rows)
}

fn parse_state(job_id: i64, text: &str) -> Result<DesktopJob, DesktopJobError> {
    serde_json::from_str(text).map_err(|source| DesktopJobError::UnreadableState { job_id, source })
}

fn state_json(state: &DesktopJob) -> Result<String, DesktopJobError> {
    serde_json::to_string(state).map_err(DesktopJobError::LineJson)
}

fn write_state(
    connection: &Connection,
    job_id: i64,
    state: &DesktopJob,
) -> Result<(), DesktopJobError> {
    connection.execute(
        "UPDATE call_media_jobs SET state = ?2, updated_at = ?3 WHERE id = ?1",
        params![job_id, state_json(state)?, Timestamp::now().to_string()],
    )?;
    Ok(())
}
