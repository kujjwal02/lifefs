//! The sweep at the start of each operation, while the lock is held. Under the lock no other
//! operation runs, so whatever it finds is from a dead one: runs left `running` or `verifying`,
//! partial files, and scratch databases. Retention runs here too.

use crate::BackupError;
use crate::folder::{hash_file, remove_if_present};
use crate::operation::Operation;
use crate::record::BackupRunRecord;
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
        self.remove_partial_files().await;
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
            BackupRun::Running { path } => {
                // A file with the final name exists only after `pg_dump` exited 0, the hash
                // and the rename, so it is a complete dump whose row update was lost: adopt it.
                match hash_file(path.as_path()).await {
                    Ok((bytes, sha256)) => Ok(Some(BackupRunEvent::DumpWritten {
                        bytes,
                        sha256,
                        at: self.backups.store.backup_clock().await?,
                    })),
                    Err(error) => {
                        let failure = if error.kind() == std::io::ErrorKind::NotFound {
                            ABANDONED_DUMP.to_owned()
                        } else {
                            format!(
                                "{ABANDONED_DUMP}; its file could not be read: {:?}",
                                error.kind()
                            )
                        };
                        // The folder scan removes partials in this folder; this covers a run
                        // the CLI made in another folder.
                        if remove_if_present(&path.partial_path()).await.is_err() {
                            tracing::warn!(backup.id = %record.id, error.kind = "partial_file_kept", "the partial dump file was not removed");
                        }
                        Ok(Some(BackupRunEvent::StepFailed { failure }))
                    }
                }
            }
            BackupRun::Verifying { .. } => Ok(Some(BackupRunEvent::StepFailed {
                failure: ABANDONED_VERIFY.to_owned(),
            })),
            BackupRun::Created { .. }
            | BackupRun::Verified { .. }
            | BackupRun::VerifyFailed { .. }
            | BackupRun::DumpFailed { .. }
            | BackupRun::Pruned { .. } => Ok(None),
        }
    }

    async fn remove_partial_files(&self) {
        let removed = async {
            for partial in self.backups.folder.partial_files().await? {
                remove_if_present(&partial).await?;
            }
            Ok::<(), std::io::Error>(())
        };
        if removed.await.is_err() {
            tracing::warn!(
                error.kind = "partial_file_kept",
                "a partial dump file was not removed"
            );
        }
    }

    async fn drop_leaked_scratch(&self) -> Result<(), BackupError> {
        let names = self
            .backups
            .store
            .database_names_with_prefix(SCRATCH_PREFIX)
            .await?;
        let tools = self.tool_run();
        for name in names {
            // A name with the prefix but not the generated shape is not this crate's; it stays.
            let Ok(scratch) = ScratchDatabase::listed(name, self.backups.target.database()) else {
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
                .is_some_and(|path| self.backups.folder.holds(path))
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
        let Some(path) = record.run.path() else {
            return Ok(());
        };
        if remove_if_present(path.as_path()).await.is_err() {
            tracing::warn!(backup.id = %record.id, error.kind = "dump_file_kept", "an old dump file was not removed; the next sweep tries again");
            return Ok(());
        }
        let at = self.backups.store.backup_clock().await?;
        self.advance(record, BackupRunEvent::Pruned { at }).await?;
        Ok(())
    }
}
