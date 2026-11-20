//! One backup operation under the lock: its start in the caller, then the dump or the restore
//! on the spawned task.

use std::sync::Arc;

use lifefs_store::backup_runs::BackupLock;

use crate::connection::PasswordFile;
use crate::folder::{BackupFolder, DumpPath, create_partial, hash_file, remove_if_present};
use crate::record::{BackupRunId, BackupRunRecord};
use crate::run::{BackupRun, BackupRunEvent, BackupRunState, DumpFile, Sha256Hex, step};
use crate::schema_check::{SchemaMismatch, check_restored};
use crate::scratch::{ScratchDatabase, ScratchOwner};
use crate::tools::{PgToolError, PgTools, ToolRun};
use crate::{BackupError, Backups};

/// Why a dump or a verification failed. The text is stored in `backup_runs.failure` and
/// returned to an admin. It can hold a tool's stderr tail, so it is never logged.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StepFailure {
    #[error(transparent)]
    Tool(#[from] PgToolError),
    #[error("the backup file could not be read or written: {0:?}")]
    File(std::io::ErrorKind),
    #[error("the backup file no longer matches its recorded SHA-256")]
    ChecksumMismatch,
    #[error(transparent)]
    Schema(#[from] SchemaMismatch),
}

impl From<std::io::Error> for StepFailure {
    fn from(error: std::io::Error) -> Self {
        Self::File(error.kind())
    }
}

pub(crate) struct Operation {
    pub(crate) backups: Arc<Backups>,
    pub(crate) tools: PgTools,
    pub(crate) folder: BackupFolder,
    pub(crate) owner: ScratchOwner,
    password_file: Option<PasswordFile>,
    // Held until the task ends; dropping it closes the session that holds the advisory lock.
    _lock: BackupLock,
}

impl Operation {
    /// Takes the lock and sweeps what a dead operation left.
    pub(crate) async fn begin(backups: Arc<Backups>) -> Result<Self, BackupError> {
        let tools = PgTools::find_all(backups.tool_dir.as_deref())?;
        let folder = BackupFolder::prepare(&backups.backup_dir)?;
        let lock = backups
            .store
            .try_lock_backups()
            .await?
            .ok_or(BackupError::Busy)?;
        let password_file = backups
            .target
            .password_file()
            .map_err(|error| BackupError::PasswordFile(error.kind()))?;
        let owner = ScratchOwner::new(
            backups.target.database().to_owned(),
            backups.store.database_oid().await?,
        );
        let operation = Self {
            backups,
            tools,
            folder,
            owner,
            password_file,
            _lock: lock,
        };
        operation.sweep().await?;
        Ok(operation)
    }

    pub(crate) fn tool_run(&self) -> ToolRun<'_> {
        ToolRun {
            tools: &self.tools,
            target: &self.backups.target,
            password_file: self.password_file.as_ref(),
            owner: &self.owner,
        }
    }

    /// Applies `event` through `step` and writes the new state, from the state just read.
    pub(crate) async fn advance(
        &self,
        record: BackupRunRecord,
        event: BackupRunEvent,
    ) -> Result<BackupRunRecord, BackupError> {
        let from = record.run.state();
        let cause = event.kind().as_str();
        let next = BackupRunRecord {
            id: record.id,
            started_at: record.started_at,
            run: step(record.run, event)?,
        };
        let row = self
            .backups
            .store
            .replace_backup_run(from.as_str(), &next.row(), cause)
            .await?
            .ok_or(BackupError::ChangedMeanwhile(next.id))?;
        Ok(BackupRunRecord::parse(row)?)
    }

    pub(crate) async fn insert_running(&self) -> Result<(BackupRunRecord, DumpPath), BackupError> {
        let id = BackupRunId::mint();
        let path = self.folder.dump_path(id);
        let running = BackupRunRecord {
            id,
            started_at: self.backups.store.backup_clock().await?,
            run: BackupRun::Running { path: path.clone() },
        };
        let row = self
            .backups
            .store
            .insert_backup_run(&running.row(), "started")
            .await?;
        Ok((BackupRunRecord::parse(row)?, path))
    }

    /// The spawned half of a create. After the rename a store error leaves the run `running`
    /// beside a complete file; the next sweep adopts it.
    pub(crate) async fn dump(
        self,
        running: BackupRunRecord,
        path: DumpPath,
    ) -> Result<BackupRunRecord, BackupError> {
        let event = match self.write_dump(&path).await {
            Ok((bytes, sha256)) => BackupRunEvent::DumpWritten {
                bytes,
                sha256,
                at: self.backups.store.backup_clock().await?,
            },
            Err(failure) => {
                if remove_if_present(&path.partial_path()).await.is_err() {
                    tracing::warn!(
                        backup.id = %running.id,
                        error.kind = "partial_file_kept",
                        "the partial dump file was not removed; the next sweep removes it"
                    );
                }
                BackupRunEvent::StepFailed {
                    failure: failure.to_string(),
                }
            }
        };
        self.advance(running, event).await
    }

    async fn write_dump(&self, path: &DumpPath) -> Result<(u64, Sha256Hex), StepFailure> {
        let partial = path.partial_path();
        create_partial(&partial).await?;
        self.tool_run().dump(&partial).await?;
        let written = hash_file(&partial).await?;
        // The rename is the commit point: a file with the final name is a complete dump. The
        // syncs keep that true after a power loss: the data before the rename, the name after.
        tokio::fs::File::open(&partial).await?.sync_all().await?;
        tokio::fs::rename(&partial, path.as_path()).await?;
        if let Some(folder) = path.as_path().parent() {
            tokio::fs::File::open(folder).await?.sync_all().await?;
        }
        Ok(written)
    }

    /// Reads the run, checks its file lies in this folder, and moves it to `verifying`.
    pub(crate) async fn start_verify(
        &self,
        id: BackupRunId,
    ) -> Result<(BackupRunRecord, DumpFile), BackupError> {
        let row = self
            .backups
            .store
            .backup_run(id.as_uuid())
            .await?
            .ok_or(BackupError::NotFound(id))?;
        let stored = BackupRunRecord::parse(row)?;
        if let Some(path) = stored.run.path()
            && !self.folder.holds(path)
        {
            return Err(BackupError::OutsideFolder(id));
        }
        let verifying = self.advance(stored, BackupRunEvent::VerifyStarted).await?;
        match &verifying.run {
            BackupRun::Verifying { dump, .. } => {
                let dump = dump.clone();
                Ok((verifying, dump))
            }
            // `step` answers VerifyStarted with Verifying or an error, so these never arrive.
            BackupRun::Running { .. }
            | BackupRun::Created { .. }
            | BackupRun::Verified { .. }
            | BackupRun::VerifyFailed { .. }
            | BackupRun::DumpFailed { .. }
            | BackupRun::Pruned { .. } => Err(BackupError::StoredRun(crate::StoredRunError {
                field: "state",
            })),
        }
    }

    /// The spawned half of a verification. A passing check stays `verified` even when the
    /// scratch database could not be dropped; the next sweep drops it.
    pub(crate) async fn restore(
        self,
        verifying: BackupRunRecord,
        dump: DumpFile,
    ) -> Result<BackupRunRecord, BackupError> {
        let event = match self.restore_and_check(&dump).await {
            Ok(()) => BackupRunEvent::RestoreChecked {
                at: self.backups.store.backup_clock().await?,
            },
            Err(failure) => BackupRunEvent::StepFailed {
                failure: failure.to_string(),
            },
        };
        let ended = self.advance(verifying, event).await?;
        // The run is verified whatever retention does; a failed prune is retried by the next
        // sweep and must not turn this outcome into an error.
        if ended.run.state() == BackupRunState::Verified
            && let Err(error) = self.prune().await
        {
            tracing::warn!(
                backup.id = %ended.id,
                error.kind = error.kind(),
                "retention did not run after the verification; the next sweep runs it"
            );
        }
        Ok(ended)
    }

    async fn restore_and_check(&self, dump: &DumpFile) -> Result<(), StepFailure> {
        let (_, sha256) = hash_file(dump.path.as_path()).await?;
        if sha256 != dump.sha256 {
            return Err(StepFailure::ChecksumMismatch);
        }
        let scratch = ScratchDatabase::generate(&self.owner);
        let tools = self.tool_run();
        tools.create_scratch(&scratch).await?;
        let checked = self.check_restore(&scratch, dump).await;
        // The scratch database goes whether the check passed or not, so a failed verification
        // leaves no copy of the store behind.
        if let Err(error) = tools.drop_scratch(&scratch).await {
            tracing::warn!(
                backup.tool = "dropdb",
                error.kind = error.kind(),
                "the scratch database was not dropped; the next sweep drops it"
            );
        }
        checked
    }

    async fn check_restore(
        &self,
        scratch: &ScratchDatabase,
        dump: &DumpFile,
    ) -> Result<(), StepFailure> {
        self.tool_run()
            .restore(scratch, dump.path.as_path())
            .await?;
        check_restored(&self.backups.target, scratch).await?;
        Ok(())
    }
}
