//! A stored run: the flat `backup_runs` row parsed once into a [`BackupRun`], and back.

use jiff::Timestamp;
use lifefs_store::backup_runs::BackupRunRow;
use uuid::Uuid;

use crate::folder::DumpPath;
use crate::run::{BackupRun, BackupRunState, DumpFile, Sha256Hex};

/// The id of one backup run: a UUID v7, so ids sort by start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BackupRunId(Uuid);

impl BackupRunId {
    pub(crate) fn mint() -> Self {
        Self(Uuid::now_v7())
    }

    #[must_use]
    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    #[must_use]
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl std::fmt::Display for BackupRunId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// One backup run as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRunRecord {
    pub id: BackupRunId,
    pub started_at: Timestamp,
    pub run: BackupRun,
}

/// A stored row that does not fit its state: the schema checks and the code disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("stored backup run {field} is missing or invalid for its state")]
pub struct StoredRunError {
    pub field: &'static str,
}

fn required<T>(value: Option<T>, field: &'static str) -> Result<T, StoredRunError> {
    value.ok_or(StoredRunError { field })
}

fn dump_path(file_path: Option<String>, id: BackupRunId) -> Result<DumpPath, StoredRunError> {
    DumpPath::parse(required(file_path, "file_path")?, id)
        .map_err(|_| StoredRunError { field: "file_path" })
}

fn dump_file(
    file_path: Option<String>,
    bytes: Option<u64>,
    sha256: Option<String>,
    id: BackupRunId,
) -> Result<DumpFile, StoredRunError> {
    Ok(DumpFile {
        path: dump_path(file_path, id)?,
        bytes: required(bytes, "bytes")?,
        sha256: Sha256Hex::parse(required(sha256, "sha256")?)
            .map_err(|_| StoredRunError { field: "sha256" })?,
    })
}

impl BackupRunRecord {
    /// # Errors
    /// [`StoredRunError`] naming the first column that the state needs and the row lacks.
    pub(crate) fn parse(row: BackupRunRow) -> Result<Self, StoredRunError> {
        let BackupRunRow {
            id,
            state,
            file_path,
            bytes,
            sha256,
            started_at,
            created_at,
            verified_at,
            pruned_at,
            failure,
        } = row;
        let id = BackupRunId::from_uuid(id);
        let state = BackupRunState::parse(&state).map_err(|_| StoredRunError { field: "state" })?;
        let created_at = || required(created_at, "created_at");
        let run = match state {
            BackupRunState::Running => BackupRun::Running {
                path: dump_path(file_path, id)?,
            },
            BackupRunState::Created => BackupRun::Created {
                dump: dump_file(file_path, bytes, sha256, id)?,
                created_at: created_at()?,
            },
            BackupRunState::Verifying => BackupRun::Verifying {
                dump: dump_file(file_path, bytes, sha256, id)?,
                created_at: created_at()?,
            },
            BackupRunState::Verified => BackupRun::Verified {
                dump: dump_file(file_path, bytes, sha256, id)?,
                created_at: created_at()?,
                verified_at: required(verified_at, "verified_at")?,
            },
            BackupRunState::VerifyFailed => BackupRun::VerifyFailed {
                dump: dump_file(file_path, bytes, sha256, id)?,
                created_at: created_at()?,
                failure: required(failure, "failure")?,
            },
            BackupRunState::DumpFailed => BackupRun::DumpFailed {
                failure: required(failure, "failure")?,
            },
            BackupRunState::Pruned => BackupRun::Pruned {
                dump: dump_file(file_path, bytes, sha256, id)?,
                created_at: created_at()?,
                pruned_at: required(pruned_at, "pruned_at")?,
            },
        };
        Ok(Self {
            id,
            started_at,
            run,
        })
    }

    pub(crate) fn row(&self) -> BackupRunRow {
        let dump = self.run.dump();
        BackupRunRow {
            id: self.id.as_uuid(),
            state: self.run.state().as_str().to_owned(),
            file_path: self.run.path().map(|path| path.as_str().to_owned()),
            bytes: dump.map(|dump| dump.bytes),
            sha256: dump.map(|dump| dump.sha256.as_str().to_owned()),
            started_at: self.started_at,
            created_at: self.run.created_at(),
            verified_at: self.run.verified_at(),
            pruned_at: self.run.pruned_at(),
            failure: self.run.failure().map(str::to_owned),
        }
    }
}
