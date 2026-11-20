//! Postgres backups for the lifefs server: `pg_dump -Fc` into a file, verification by a restore
//! into a scratch database, and one `backup_runs` row per run. Rewrite of mrec `backup`, whose
//! SQLite snapshot and tar archive have no Postgres counterpart; its shape stays: create, then
//! verify, each checked by checksum, with errors that hold no content.

mod pg_tools;
mod run;
mod scratch;

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use lifefs_store::Store;
use lifefs_store::backup_runs::{BackupRunRow, DumpFile};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;
use uuid::Uuid;

pub use pg_tools::DatabaseUrlError;
use pg_tools::{PgTarget, PgToolError};
pub use run::{BackupRun, BackupRunError, BackupRunEvent, UnknownBackupRunState, step};
use scratch::ScratchDatabase;

const HASH_CHUNK_BYTES: usize = 64 * 1024;

/// A backup operation that did not record an outcome. Messages hold no URL and no tool output.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error(transparent)]
    DatabaseUrl(#[from] DatabaseUrlError),
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    #[error("backup run {0} does not exist")]
    NotFound(Uuid),
    #[error(transparent)]
    Transition(#[from] BackupRunError),
    /// Another call moved the run first, such as a second verification of the same run.
    #[error("backup run {0} changed state during the operation")]
    ChangedMeanwhile(Uuid),
    #[error("stored backup run {field} is invalid")]
    StoredRun { field: &'static str },
}

/// Why a dump or a verification failed. The text is stored in `backup_runs.failure`.
#[derive(Debug, thiserror::Error)]
enum StepFailure {
    #[error(transparent)]
    Tool(#[from] PgToolError),
    #[error("the backup file could not be read or written: {0:?}")]
    File(std::io::ErrorKind),
    #[error("the backup file path is not UTF-8")]
    PathNotUtf8,
    #[error("the backup file no longer matches its recorded SHA-256")]
    ChecksumMismatch,
    #[error("the restored database holds no tables")]
    NoTables,
}

/// One backup run as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRunRecord {
    pub id: Uuid,
    pub state: BackupRun,
    pub file_path: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub started_at: Timestamp,
    pub created_at: Option<Timestamp>,
    pub verified_at: Option<Timestamp>,
    pub failure: Option<String>,
}

fn record(row: BackupRunRow) -> Result<BackupRunRecord, BackupError> {
    let state =
        BackupRun::parse(&row.state).map_err(|_| BackupError::StoredRun { field: "state" })?;
    Ok(BackupRunRecord {
        id: row.id,
        state,
        file_path: row.file_path,
        bytes: row.bytes,
        sha256: row.sha256,
        started_at: row.started_at,
        created_at: row.created_at,
        verified_at: row.verified_at,
        failure: row.failure,
    })
}

struct WrittenDump {
    bytes: u64,
    sha256: String,
}

/// Creates and verifies backups of the one configured database.
#[derive(Clone)]
pub struct BackupService {
    store: Store,
    target: PgTarget,
}

impl BackupService {
    /// # Errors
    /// [`BackupError::DatabaseUrl`] when `database_url` lacks a host, user or database name.
    pub fn new(store: Store, database_url: &str) -> Result<Self, BackupError> {
        Ok(Self {
            store,
            target: PgTarget::parse(database_url)?,
        })
    }

    /// Dumps the database into a new file in `backup_dir` and records the run. A failed dump
    /// returns the run in [`BackupRun::Failed`], not an error.
    ///
    /// # Errors
    /// [`BackupError`] when the run cannot be recorded.
    pub async fn create(&self, backup_dir: &Path) -> Result<BackupRunRecord, BackupError> {
        let id = Uuid::now_v7();
        let running = BackupRun::Running;
        self.store.insert_backup_run(id, running.as_str()).await?;
        let dump_file = backup_dir.join(format!("lifefs-{id}.dump"));
        let row = match self.write_dump(backup_dir, &dump_file).await {
            Ok((file_path, written)) => {
                let created = step(running, BackupRunEvent::DumpSucceeded)?;
                let dump = DumpFile {
                    file_path: &file_path,
                    bytes: written.bytes,
                    sha256: &written.sha256,
                };
                self.store
                    .mark_backup_created(id, running.as_str(), created.as_str(), dump)
                    .await?
            }
            Err(failure) => self.fail(id, running, &failure).await?,
        };
        record(row.ok_or(BackupError::ChangedMeanwhile(id))?)
    }

    /// Restores the run's file into a scratch database, checks it, and drops the scratch
    /// database. A failed check returns the run in [`BackupRun::Failed`], not an error.
    ///
    /// # Errors
    /// [`BackupError::NotFound`] for an unknown id, [`BackupError::Transition`] when the run has
    /// no file to verify or is being verified, and store errors.
    pub async fn verify(&self, id: Uuid) -> Result<BackupRunRecord, BackupError> {
        let stored = self
            .store
            .backup_run(id)
            .await?
            .ok_or(BackupError::NotFound(id))?;
        let stored = record(stored)?;
        let verifying = step(stored.state, BackupRunEvent::VerifyStarted)?;
        self.store
            .mark_backup_verifying(id, stored.state.as_str(), verifying.as_str())
            .await?
            .ok_or(BackupError::ChangedMeanwhile(id))?;
        let dump_file = stored
            .file_path
            .map(PathBuf::from)
            .ok_or(BackupError::StoredRun { field: "file_path" })?;
        let recorded_sha256 = stored
            .sha256
            .ok_or(BackupError::StoredRun { field: "sha256" })?;
        let row = match self.restore_and_check(&dump_file, &recorded_sha256).await {
            Ok(()) => {
                let verified = step(verifying, BackupRunEvent::RestoreChecked)?;
                self.store
                    .mark_backup_verified(id, verifying.as_str(), verified.as_str())
                    .await?
            }
            Err(failure) => self.fail(id, verifying, &failure).await?,
        };
        record(row.ok_or(BackupError::ChangedMeanwhile(id))?)
    }

    async fn fail(
        &self,
        id: Uuid,
        current: BackupRun,
        failure: &StepFailure,
    ) -> Result<Option<BackupRunRow>, BackupError> {
        let failed = step(current, BackupRunEvent::StepFailed)?;
        Ok(self
            .store
            .mark_backup_failed(id, current.as_str(), failed.as_str(), &failure.to_string())
            .await?)
    }

    async fn write_dump(
        &self,
        backup_dir: &Path,
        dump_file: &Path,
    ) -> Result<(String, WrittenDump), StepFailure> {
        let file_path = dump_file
            .to_str()
            .ok_or(StepFailure::PathNotUtf8)?
            .to_owned();
        tokio::fs::create_dir_all(backup_dir)
            .await
            .map_err(|error| StepFailure::File(error.kind()))?;
        self.target.dump(dump_file).await?;
        Ok((file_path, hash_file(dump_file).await?))
    }

    async fn restore_and_check(
        &self,
        dump_file: &Path,
        recorded_sha256: &str,
    ) -> Result<(), StepFailure> {
        if hash_file(dump_file).await?.sha256 != recorded_sha256 {
            return Err(StepFailure::ChecksumMismatch);
        }
        let scratch = ScratchDatabase::generate();
        self.target.create_scratch(&scratch).await?;
        let checked = self.check_restore(&scratch, dump_file).await;
        // The scratch database goes whether the check passed or not, so a failed verification
        // leaves no copy of the store behind.
        let dropped = self.target.drop_scratch(&scratch).await;
        checked?;
        dropped?;
        Ok(())
    }

    async fn check_restore(
        &self,
        scratch: &ScratchDatabase,
        dump_file: &Path,
    ) -> Result<(), StepFailure> {
        self.target.restore(scratch, dump_file).await?;
        if self.target.public_table_count(scratch).await? > 0 {
            Ok(())
        } else {
            Err(StepFailure::NoTables)
        }
    }
}

async fn hash_file(dump_file: &Path) -> Result<WrittenDump, StepFailure> {
    let file_failure = |error: std::io::Error| StepFailure::File(error.kind());
    let mut file = tokio::fs::File::open(dump_file)
        .await
        .map_err(file_failure)?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0_u8; HASH_CHUNK_BYTES];
    let mut bytes: u64 = 0;
    loop {
        let read_bytes = file.read(&mut chunk).await.map_err(file_failure)?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(chunk.get(..read_bytes).unwrap_or_default());
        bytes = bytes.saturating_add(u64::try_from(read_bytes).unwrap_or(u64::MAX));
    }
    let digest = hasher.finalize();
    let sha256 = digest
        .iter()
        .fold(String::with_capacity(digest.len() * 2), |mut hex, byte| {
            use std::fmt::Write as _;
            // Writing to a String cannot fail.
            let _infallible = write!(hex, "{byte:02x}");
            hex
        });
    Ok(WrittenDump { bytes, sha256 })
}
