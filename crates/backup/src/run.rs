//! The lifecycle of one backup run: a closed enum and a pure `step`.

/// Where a backup run stands. Stored as [`BackupRun::as_str`] in `backup_runs.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackupRun {
    /// `pg_dump` is writing the file.
    Running,
    /// The file exists with its byte count and SHA-256.
    Created,
    /// A restore into a scratch database is under way.
    Verifying,
    /// The file restored and the restored database held tables.
    Verified,
    /// The dump or the verification failed. The row's failure text says which step.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackupRunEvent {
    DumpSucceeded,
    VerifyStarted,
    RestoreChecked,
    StepFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a backup run that is {} does not take {event:?}", .current.as_str())]
pub struct BackupRunError {
    pub current: BackupRun,
    pub event: BackupRunEvent,
}

/// A stored state name outside the set: the schema and the code disagree.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("backup run state must be one of running, created, verifying, verified, failed")]
pub struct UnknownBackupRunState;

impl BackupRun {
    pub const VARIANTS: [Self; 5] = [
        Self::Running,
        Self::Created,
        Self::Verifying,
        Self::Verified,
        Self::Failed,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Created => "created",
            Self::Verifying => "verifying",
            Self::Verified => "verified",
            Self::Failed => "failed",
        }
    }

    /// # Errors
    /// [`UnknownBackupRunState`] when `text` names no state.
    pub fn parse(text: &str) -> Result<Self, UnknownBackupRunState> {
        Self::VARIANTS
            .into_iter()
            .find(|state| state.as_str() == text)
            .ok_or(UnknownBackupRunState)
    }
}

/// The next state. A verified file can be verified again; a failed run is final.
///
/// # Errors
/// [`BackupRunError`] when `current` does not take `event`.
pub fn step(current: BackupRun, event: BackupRunEvent) -> Result<BackupRun, BackupRunError> {
    let refused = BackupRunError { current, event };
    match (current, event) {
        (BackupRun::Running, BackupRunEvent::DumpSucceeded) => Ok(BackupRun::Created),
        (BackupRun::Created | BackupRun::Verified, BackupRunEvent::VerifyStarted) => {
            Ok(BackupRun::Verifying)
        }
        (BackupRun::Verifying, BackupRunEvent::RestoreChecked) => Ok(BackupRun::Verified),
        (BackupRun::Running | BackupRun::Verifying, BackupRunEvent::StepFailed) => {
            Ok(BackupRun::Failed)
        }
        (
            BackupRun::Created | BackupRun::Verifying | BackupRun::Verified | BackupRun::Failed,
            BackupRunEvent::DumpSucceeded,
        )
        | (
            BackupRun::Running | BackupRun::Verifying | BackupRun::Failed,
            BackupRunEvent::VerifyStarted,
        )
        | (
            BackupRun::Running | BackupRun::Created | BackupRun::Verified | BackupRun::Failed,
            BackupRunEvent::RestoreChecked,
        )
        | (
            BackupRun::Created | BackupRun::Verified | BackupRun::Failed,
            BackupRunEvent::StepFailed,
        ) => Err(refused),
    }
}
