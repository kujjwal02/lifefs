//! The sweep at the start of each operation, while the lock is held. Under the lock no other
//! operation runs, so whatever it finds is from a dead one: runs left `running` or `verifying`,
//! partial files, and scratch databases. Retention runs here too.

use crate::BackupError;
use std::path::Path;

use crate::folder::{DumpPath, hash_file, remove_if_present};
use crate::operation::Operation;
use crate::record::{BackupRunId, BackupRunRecord};
use crate::run::{BackupRun, BackupRunEvent, BackupRunState};
use crate::scratch::{SCRATCH_PREFIX, ScratchDatabase};

/// Verified runs kept per folder. Every run in the folder older than the oldest of them loses
/// its file, whatever its state: a newer verified backup replaces it.
pub(crate) const RETAINED_VERIFIED_RUNS: usize = 5;

const ABANDONED_DUMP: &str = "the run stopped before the dump finished";
const ABANDONED_VERIFY: &str = "the run stopped before the verification finished";

impl Operation {
    pub(crate) async fn sweep(&self) -> Result<(), BackupError> {
        self.recover_runs().await?;
        self.remove_partial_files().await?;
        self.drop_leaked_scratch().await?;
        self.prune().await
    }

    async fn recover_runs(&self) -> Result<(), BackupError> {
        let states =
            [BackupRunState::Running, BackupRunState::Verifying].map(BackupRunState::as_str);
        let rows = self.backups.store.backup_runs_in_states(&states).await?;
        for row in rows {
            let record = BackupRunRecord::parse(row)?;
            let id = record.id;
            let Some(event) = self.recovery_event(&record).await? else {
                continue;
            };
            let recovered = self.advance(record, event).await?;
            tracing::info!(
                backup.id = %id,
                backup.state = recovered.run.state().as_str(),
                "the backup sweep ended a run a dead operation left"
            );
        }
        Ok(())
    }

    async fn recovery_event(
        &self,
        record: &BackupRunRecord,
    ) -> Result<Option<BackupRunEvent>, BackupError> {
        match &record.run {
            // A file outside this folder may sit on another host or an unmounted disk, where
            // its absence proves nothing; the operation that owns that folder recovers it.
            BackupRun::Running { path } if self.folder.holds(path) => {
                self.recover_dump(record.id, path).await
            }
            BackupRun::Verifying { .. } => Ok(Some(BackupRunEvent::StepFailed {
                failure: ABANDONED_VERIFY.to_owned(),
            })),
            BackupRun::Running { .. }
            | BackupRun::Created { .. }
            | BackupRun::Verified { .. }
            | BackupRun::VerifyFailed { .. }
            | BackupRun::DumpFailed { .. }
            | BackupRun::Pruned { .. } => Ok(None),
        }
    }

    /// A file with the final name exists only after `pg_dump` exited 0, the hash and the
    /// rename, so it is a complete dump whose row update was lost: adopt it. No file means the
    /// dump died. A file that cannot be read may still be complete, so the run stays for a
    /// later sweep.
    async fn recover_dump(
        &self,
        id: BackupRunId,
        path: &DumpPath,
    ) -> Result<Option<BackupRunEvent>, BackupError> {
        match hash_file(path.as_path()).await {
            Ok((bytes, sha256)) => Ok(Some(BackupRunEvent::DumpWritten {
                bytes,
                sha256,
                at: self.backups.store.backup_clock().await?,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Some(BackupRunEvent::StepFailed {
                    failure: ABANDONED_DUMP.to_owned(),
                }))
            }
            Err(_) => {
                warn_unreadable(id);
                Ok(None)
            }
        }
    }

    /// Removes the partial files of this database's runs. A partial with no run here may belong
    /// to another database that shares the folder, so it stays. Recovery has already failed
    /// every run whose partial this removes, so no live dump loses its file.
    async fn remove_partial_files(&self) -> Result<(), BackupError> {
        let Ok(partials) = self.folder.partial_files().await else {
            tracing::warn!(
                error.kind = "folder_unreadable",
                "the backup folder could not be listed"
            );
            return Ok(());
        };
        for (id, partial) in partials {
            if self.backups.store.backup_run(id.as_uuid()).await?.is_some() {
                remove_logged(&partial).await;
            }
        }
        Ok(())
    }

    async fn drop_leaked_scratch(&self) -> Result<(), BackupError> {
        let names = self
            .backups
            .store
            .database_names_with_prefix(SCRATCH_PREFIX)
            .await?;
        let tools = self.tool_run();
        for name in names {
            // A name in another database's shape, or not in the generated shape, stays.
            let Ok(scratch) = ScratchDatabase::listed(name, &self.owner) else {
                continue;
            };
            if let Err(error) = tools.drop_scratch(&scratch).await {
                tracing::warn!(
                    backup.tool = "dropdb",
                    error.kind = error.kind(),
                    "a leaked scratch database was not dropped; the next sweep tries again"
                );
            }
        }
        Ok(())
    }

    /// Keeps the newest [`RETAINED_VERIFIED_RUNS`] verified runs of this folder and deletes the
    /// files of every older run in it.
    pub(crate) async fn prune(&self) -> Result<(), BackupError> {
        let states = [
            BackupRunState::Created,
            BackupRunState::Verified,
            BackupRunState::VerifyFailed,
        ]
        .map(BackupRunState::as_str);
        let rows = self.backups.store.backup_runs_in_states(&states).await?;
        let mut in_folder = Vec::with_capacity(rows.len());
        for row in rows {
            let record = BackupRunRecord::parse(row)?;
            if record
                .run
                .path()
                .is_some_and(|path| self.folder.holds(path))
            {
                in_folder.push(record);
            }
        }
        // Newest first, as the store returns them.
        let Some(oldest_kept) = in_folder
            .iter()
            .enumerate()
            .filter(|(_, record)| record.run.state() == BackupRunState::Verified)
            .nth(RETAINED_VERIFIED_RUNS - 1)
            .map(|(index, _)| index)
        else {
            return Ok(());
        };
        for record in in_folder.into_iter().skip(oldest_kept + 1) {
            self.prune_one(record).await?;
        }
        Ok(())
    }

    async fn prune_one(&self, record: BackupRunRecord) -> Result<(), BackupError> {
        let Some(path) = record.run.path().map(|path| path.as_path().to_path_buf()) else {
            return Ok(());
        };
        let id = record.id;
        // The row moves first: a failed removal then leaks a file, never a verified row whose
        // file is gone.
        let at = self.backups.store.backup_clock().await?;
        self.advance(record, BackupRunEvent::Pruned { at }).await?;
        if remove_if_present(&path).await.is_err() {
            tracing::warn!(
                backup.id = %id,
                error.kind = "dump_file_kept",
                "a pruned dump file was not removed; remove it by hand"
            );
        }
        Ok(())
    }
}

async fn remove_logged(file: &Path) {
    if remove_if_present(file).await.is_err() {
        tracing::warn!(
            error.kind = "partial_file_kept",
            "a partial dump file was not removed; the next sweep tries again"
        );
    }
}

fn warn_unreadable(id: BackupRunId) {
    tracing::warn!(
        backup.id = %id,
        error.kind = "dump_file_unreadable",
        "an abandoned run's dump file could not be read; the run stays running"
    );
}
