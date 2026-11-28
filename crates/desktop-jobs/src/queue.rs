//! The SQLite file that holds the desktop jobs. The app enqueues from its own process and the
//! host claims from another, so every write takes the database lock up front.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::CallKey;
use rusqlite::{Connection, TransactionBehavior, params};

use crate::error::DesktopJobError;
use crate::job::{ClaimedRun, DesktopJob, DesktopJobEvent, DesktopJobId, JobFailure};
use crate::job_history::{NewJob, store_new_job, store_step};
use crate::job_transitions::claimed_run;
use crate::speaker_models::SpeakerStep;
use crate::stems::has_stems;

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
-- Every state change of a job, in order, for `lifefs-jobs history`.
-- `to_state` holds the state's JSON, as the job row does.
CREATE TABLE IF NOT EXISTS call_media_job_transitions (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id      INTEGER NOT NULL,
    from_state  TEXT NOT NULL,
    event       TEXT NOT NULL,
    to_state    TEXT NOT NULL,
    at          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS call_media_job_transitions_job
    ON call_media_job_transitions (job_id);
-- The owner alerts the app has announced, so an app start does not announce one again.
-- `action` holds the alert's name: an owner action, or a skip the owner is told of.
CREATE TABLE IF NOT EXISTS owner_alerts (
    job_id  INTEGER NOT NULL,
    action  TEXT NOT NULL,
    PRIMARY KEY (job_id, action)
);
-- User Stops and resumes the app could not write to their call folder. The folder's job moves
-- them into its `stop_cuts.json` before any step reads the folder.
CREATE TABLE IF NOT EXISTS stop_marks (
    folder  TEXT NOT NULL,
    mark    TEXT NOT NULL CHECK (mark IN ('stop', 'resume')),
    at      TEXT NOT NULL,
    PRIMARY KEY (folder, mark, at)
);
-- Older hosts kept archive receipts here, and nothing reads them: the receipt lives in the call
-- folder, and the purge builds a missing one again from Drive.
DROP TABLE IF EXISTS archive_receipts;
";

/// A job the host holds, in `DesktopJob::Running`.
#[derive(Debug, Clone)]
pub(crate) struct ClaimedJob {
    pub job_id: DesktopJobId,
    pub call_key: CallKey,
    pub folder: PathBuf,
    /// The run's counts, which say what a failure of it does to the job.
    pub run: ClaimedRun,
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
        let queued = DesktopJob::Queued {
            attempts_done: 0,
            interrupted_runs: 0,
        };
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        store_new_job(
            &transaction,
            call_key,
            folder_text,
            &queued,
            NewJob::Enqueued,
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Queues again every job a dead host left running, and fails a job whose run died with
    /// its host three times. The host calls it once at start. Returns how many it found.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub(crate) fn requeue_interrupted(&self) -> Result<u64, DesktopJobError> {
        let mut requeued = 0;
        self.for_each_row(|row| match &row.state {
            DesktopJob::Running { .. } => {
                requeued += 1;
                Ok(Some(DesktopJobEvent::HostRestarted))
            }
            DesktopJob::Queued { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Done { .. }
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
    pub(crate) fn requeue_waiting_for_model(&self) -> Result<(), DesktopJobError> {
        self.for_each_row(|row| match &row.state {
            DesktopJob::Failed {
                failure: JobFailure::ModelNotInstalled,
                ..
            } => Ok(Some(DesktopJobEvent::ModelInstalled)),
            DesktopJob::Failed {
                failure:
                    JobFailure::Refused
                    | JobFailure::Local
                    | JobFailure::RetriesSpent
                    | JobFailure::DriveNeedsConsent
                    | JobFailure::ModelsUnreadable,
                ..
            }
            | DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Done { .. } => Ok(None),
        })
    }

    /// Queues again every done job whose diarise step waits for its models: they were missing,
    /// or their folder did not read. The host calls it once the models are on disk. The run
    /// that follows only diarises: every other step left its record. A job whose stems are gone
    /// is marked so and not queued. A call folder that cannot be read now is left for the next
    /// pass.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `UnreadableState`.
    pub(crate) fn requeue_speakerless_done(&self) -> Result<(), DesktopJobError> {
        self.for_each_row(|row| match &row.state {
            DesktopJob::Done {
                speakers: SpeakerStep::Skipped { reason },
                ..
            } if reason.waits_for_models() => {
                let event = match has_stems(Path::new(&row.folder)) {
                    Ok(true) => DesktopJobEvent::SpeakerModelsInstalled,
                    Ok(false) => DesktopJobEvent::SpeakerMediaGone,
                    Err(_) => return Ok(None),
                };
                Ok(Some(event))
            }
            DesktopJob::Done { .. }
            | DesktopJob::Queued { .. }
            | DesktopJob::Running { .. }
            | DesktopJob::WaitingRetry { .. }
            | DesktopJob::AwaitingOwner { .. }
            | DesktopJob::Failed { .. } => Ok(None),
        })
    }

    /// Queues the job of `folder` again, at the user's request, when it failed or waits for a
    /// retry or for the owner. A job in another state, or a folder never queued, stays as it is.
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
                DesktopJob::Failed { .. }
                | DesktopJob::WaitingRetry { .. }
                | DesktopJob::AwaitingOwner { .. } => {
                    store_step(
                        &transaction,
                        row.job_id,
                        &row.state,
                        DesktopJobEvent::RequeueRequested,
                    )?;
                }
                DesktopJob::Queued { .. }
                | DesktopJob::Running { .. }
                | DesktopJob::Done { .. } => {}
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
    pub(crate) fn claim_due(&self, now: Timestamp) -> Result<Option<ClaimedJob>, DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = read_rows(&transaction)?;
        for row in rows {
            let event = match &row.state {
                DesktopJob::Queued { .. } => DesktopJobEvent::Claimed,
                DesktopJob::WaitingRetry { due_at, .. }
                | DesktopJob::AwaitingOwner { due_at, .. }
                    if *due_at <= now =>
                {
                    DesktopJobEvent::RetryDue
                }
                DesktopJob::WaitingRetry { .. }
                | DesktopJob::AwaitingOwner { .. }
                | DesktopJob::Running { .. }
                | DesktopJob::Done { .. }
                | DesktopJob::Failed { .. } => continue,
            };
            // Parsed before the row is marked running: a row that can never run must not be
            // claimed again by every later pass.
            let Ok(call_key) = CallKey::parse(&row.call_key) else {
                tracing::warn!(
                    job.id = row.job_id.as_i64(),
                    "a job row holds an unreadable call key"
                );
                store_step(
                    &transaction,
                    row.job_id,
                    &row.state,
                    DesktopJobEvent::RowUnreadable,
                )?;
                continue;
            };
            let running = store_step(&transaction, row.job_id, &row.state, event)?;
            // An error drops the transaction, which rolls the claim back.
            let run = claimed_run(&row.state, event, &running)?;
            transaction.commit()?;
            return Ok(Some(ClaimedJob {
                job_id: row.job_id,
                call_key,
                folder: PathBuf::from(row.folder),
                run,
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
    pub(crate) fn apply(
        &self,
        job_id: DesktopJobId,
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
        let next = store_step(&transaction, job_id, &current, event)?;
        transaction.commit()?;
        Ok(next)
    }

    pub(crate) fn for_each_row(
        &self,
        mut event_of: impl FnMut(&JobRow) -> Result<Option<DesktopJobEvent>, DesktopJobError>,
    ) -> Result<(), DesktopJobError> {
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in read_rows(&transaction)? {
            if let Some(event) = event_of(&row)? {
                store_step(&transaction, row.job_id, &row.state, event)?;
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

pub(crate) struct JobRow {
    job_id: DesktopJobId,
    call_key: String,
    folder: String,
    pub(crate) state: DesktopJob,
}

/// Every row whose state this build can read, for a write. A row whose state it cannot read is
/// left out and left as it is: a newer build wrote it, and that build reads it again after an
/// upgrade. The app's list shows it as unreadable.
fn read_rows(connection: &Connection) -> Result<Vec<JobRow>, DesktopJobError> {
    let mut statement = connection
        .prepare("SELECT id, call_key, folder, state FROM call_media_jobs ORDER BY id")?;
    let raw_rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, DesktopJobId>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut rows = Vec::with_capacity(raw_rows.len());
    for (job_id, call_key, folder, state_text) in raw_rows {
        if let Ok(state) = parse_state(job_id, &state_text) {
            rows.push(JobRow {
                job_id,
                call_key,
                folder,
                state,
            });
        }
    }
    Ok(rows)
}

pub(crate) fn parse_state(job_id: DesktopJobId, text: &str) -> Result<DesktopJob, DesktopJobError> {
    serde_json::from_str(text).map_err(|source| DesktopJobError::UnreadableState { job_id, source })
}

pub(crate) fn state_json(state: &DesktopJob) -> Result<String, DesktopJobError> {
    serde_json::to_string(state).map_err(DesktopJobError::LineJson)
}
