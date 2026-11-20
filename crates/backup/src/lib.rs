//! Postgres backups for the lifefs server: `pg_dump -Fc` into a file, verification by a restore
//! into a scratch database, and one `backup_runs` row per run. Rewrite of mrec `backup`, whose
//! SQLite snapshot and tar archive have no Postgres counterpart; its shape stays: create, then
//! verify, each checked by checksum, with errors that hold no content.
//!
//! One operation runs at a time per database, under a Postgres advisory lock that the server
//! and the CLI share. Each operation first sweeps what a dead one left, within the request, then
//! runs its slow part on a task it owns, so a dropped request cannot stop a dump or a
//! verification halfway.

mod connection;
mod folder;
mod operation;
mod record;
mod run;
mod run_step;
mod schema_check;
mod scratch;
mod sweep;
mod tools;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lifefs_store::Store;
use tokio::task::JoinHandle;
use tracing::Instrument as _;

pub use connection::DatabaseUrlError;
use connection::PgTarget;
use folder::BackupFolder;
pub use folder::{DumpPath, FolderError};
use operation::Operation;
pub use record::{BackupRunId, BackupRunRecord, StoredRunError};
pub use run::{BackupRun, BackupRunError, BackupRunEventKind, BackupRunState, DumpFile, Sha256Hex};
use tools::PgTools;
pub use tools::ToolMissing;

/// The most runs [`BackupService::recent`] returns.
const RECENT_RUNS_LIMIT: u32 = 50;

/// A backup operation that did not record an outcome. Messages hold no URL and no tool output,
/// so each may be logged.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(transparent)]
    DatabaseUrl(#[from] DatabaseUrlError),
    /// The folder could not be prepared at start; operations fail until it is fixed and the
    /// service starts again.
    #[error(transparent)]
    Folder(#[from] FolderError),
    #[error(transparent)]
    ToolMissing(#[from] ToolMissing),
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    /// Another backup or verification holds the lock, in this process or another.
    #[error("another backup operation is running")]
    Busy,
    #[error("backup run {0} does not exist")]
    NotFound(BackupRunId),
    #[error(transparent)]
    Transition(#[from] BackupRunError),
    /// Another writer moved the run first. The lock makes this a sign of a manual edit.
    #[error("backup run {0} changed state during the operation")]
    ChangedMeanwhile(BackupRunId),
    #[error(transparent)]
    StoredRun(#[from] StoredRunError),
    /// The run's file is not in this service's backup folder.
    #[error("backup run {0} has its file outside the backup folder")]
    OutsideFolder(BackupRunId),
    #[error("the password file could not be written: {0:?}")]
    PasswordFile(std::io::ErrorKind),
    /// The task that ran the operation panicked or was cancelled by shutdown.
    #[error("the backup task ended without an outcome")]
    TaskEnded,
}

impl BackupError {
    /// A closed code for logs.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::DatabaseUrl(_) => "database_url",
            Self::Folder(_) => "folder",
            Self::ToolMissing(_) => "tool_missing",
            Self::Store(_) => "store",
            Self::Busy => "busy",
            Self::NotFound(_) => "not_found",
            Self::Transition(_) => "transition",
            Self::ChangedMeanwhile(_) => "changed_meanwhile",
            Self::StoredRun(_) => "stored_run",
            Self::OutsideFolder(_) => "outside_folder",
            Self::PasswordFile(_) => "password_file",
            Self::TaskEnded => "task_ended",
        }
    }
}

/// An operation that has started: the run as it stood when the task took over, and the task.
/// Dropping it detaches the task; the task still runs to the end.
pub struct BackupOperation {
    pub started: BackupRunRecord,
    finished: JoinHandle<Result<BackupRunRecord, BackupError>>,
}

impl BackupOperation {
    /// Waits for the task and returns the run's end state.
    ///
    /// # Errors
    /// The task's [`BackupError`], or [`BackupError::TaskEnded`] when it panicked.
    pub async fn finish(self) -> Result<BackupRunRecord, BackupError> {
        self.finished.await.map_err(|_| BackupError::TaskEnded)?
    }
}

pub(crate) struct Backups {
    store: Store,
    target: PgTarget,
    backup_dir: PathBuf,
    tool_dir: Option<PathBuf>,
}

/// Creates, verifies and lists backups of the one configured database.
#[derive(Clone)]
pub struct BackupService {
    backups: Arc<Backups>,
}

impl BackupService {
    /// Parses the URL, prepares `backup_dir` (created 0700 when missing), and looks up the four
    /// Postgres tools in `tool_dir`, or on `PATH` when it is `None`. An unusable folder or a
    /// missing tool is logged here so a start shows it at once. Each operation prepares the
    /// folder and looks up the tools again, so a fix takes effect without a restart. Listing
    /// works either way, and the server still starts.
    ///
    /// # Errors
    /// [`BackupError::DatabaseUrl`] for an unusable URL.
    pub fn start(
        store: Store,
        database_url: &str,
        backup_dir: &Path,
        tool_dir: Option<&Path>,
    ) -> Result<Self, BackupError> {
        let target = PgTarget::parse(database_url)?;
        let folder = BackupFolder::prepare(backup_dir);
        let tools = PgTools::find_all(tool_dir);
        log_unusable(folder.as_ref().err().copied(), tools.as_ref().err());
        Ok(Self {
            backups: Arc::new(Backups {
                store,
                target,
                backup_dir: backup_dir.to_path_buf(),
                tool_dir: tool_dir.map(Path::to_path_buf),
            }),
        })
    }

    /// Sweeps, records a new run in `running`, and starts the dump on its own task.
    ///
    /// # Errors
    /// [`BackupError::Busy`] while another operation runs, [`BackupError::ToolMissing`], and
    /// store errors.
    pub async fn create(&self) -> Result<BackupOperation, BackupError> {
        let operation = Operation::begin(self.backups.clone()).await?;
        let (started, path) = operation.insert_running().await?;
        let finished = spawn_logged(started.id, operation.dump(started.clone(), path));
        Ok(BackupOperation { started, finished })
    }

    /// Sweeps, moves the run to `verifying`, and starts the restore on its own task.
    ///
    /// # Errors
    /// [`BackupError::Busy`], [`BackupError::NotFound`], [`BackupError::OutsideFolder`],
    /// [`BackupError::Transition`] when the run has no file to verify, and store errors.
    pub async fn verify(&self, id: BackupRunId) -> Result<BackupOperation, BackupError> {
        let operation = Operation::begin(self.backups.clone()).await?;
        let (started, dump) = operation.start_verify(id).await?;
        let finished = spawn_logged(started.id, operation.restore(started.clone(), dump));
        Ok(BackupOperation { started, finished })
    }

    /// # Errors
    /// [`BackupError::NotFound`] for an unknown id, and store errors.
    pub async fn run(&self, id: BackupRunId) -> Result<BackupRunRecord, BackupError> {
        let row = self
            .backups
            .store
            .backup_run(id.as_uuid())
            .await?
            .ok_or(BackupError::NotFound(id))?;
        Ok(BackupRunRecord::parse(row)?)
    }

    /// The newest [`RECENT_RUNS_LIMIT`] runs, newest first.
    ///
    /// # Errors
    /// Store errors, and [`BackupError::StoredRun`] for a row that does not fit its state.
    pub async fn recent(&self) -> Result<Vec<BackupRunRecord>, BackupError> {
        let rows = self
            .backups
            .store
            .recent_backup_runs(RECENT_RUNS_LIMIT)
            .await?;
        // One bad row must not hide the others from the admin who has to inspect it.
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let id = row.id;
                BackupRunRecord::parse(row)
                    .inspect_err(|_| {
                        tracing::warn!(
                            backup.id = %id,
                            error.kind = "stored_run",
                            "a stored backup run could not be read; the list leaves it out"
                        );
                    })
                    .ok()
            })
            .collect())
    }
}

fn log_unusable(folder: Option<FolderError>, tool: Option<&ToolMissing>) {
    if let Some(error) = folder {
        warn_folder(error);
    }
    if let Some(missing) = tool {
        warn_tool(missing);
    }
}

fn warn_folder(error: FolderError) {
    tracing::warn!(
        error.kind = error.kind(),
        "the backup folder cannot be used; backups fail until it is fixed"
    );
}

fn warn_tool(missing: &ToolMissing) {
    tracing::warn!(
        backup.tool = missing.tool,
        error.kind = "tool_missing",
        "a Postgres client tool is missing; backups fail until it is installed"
    );
}

fn spawn_logged(
    id: BackupRunId,
    work: impl Future<Output = Result<BackupRunRecord, BackupError>> + Send + 'static,
) -> JoinHandle<Result<BackupRunRecord, BackupError>> {
    // The task outlives the request; it keeps the request's span so its logs stay correlated.
    tokio::spawn(
        async move {
            let outcome = work.await;
            match &outcome {
                Ok(record) => tracing::info!(
                    backup.id = %id,
                    backup.state = record.run.state().as_str(),
                    "backup operation ended"
                ),
                Err(error) => tracing::warn!(
                    backup.id = %id,
                    error.kind = error.kind(),
                    "backup operation did not record its end; the next operation sweeps the run"
                ),
            }
            outcome
        }
        .in_current_span(),
    )
}
