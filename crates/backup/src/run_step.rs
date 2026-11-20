//! The events of a backup run and the pure `step` that applies them. The transition table is in
//! the `run` module.

use jiff::Timestamp;

use crate::run::{BackupRun, BackupRunState, DumpFile, Sha256Hex};

/// What happened to a backup run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackupRunEvent {
    /// `pg_dump` exited 0, the file was hashed and renamed to its final name.
    DumpWritten {
        bytes: u64,
        sha256: Sha256Hex,
        at: Timestamp,
    },
    /// The dump or the verification failed, or a sweep found the run abandoned.
    StepFailed {
        failure: String,
    },
    VerifyStarted,
    /// The restored database matched the live schema.
    RestoreChecked {
        at: Timestamp,
    },
    /// Retention deleted the file.
    Pruned {
        at: Timestamp,
    },
}

/// The name of a [`BackupRunEvent`], for errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackupRunEventKind {
    DumpWritten,
    StepFailed,
    VerifyStarted,
    RestoreChecked,
    Pruned,
}

impl BackupRunEventKind {
    /// Stored as the cause of a `backup_run_transitions` row.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DumpWritten => "dump_written",
            Self::StepFailed => "step_failed",
            Self::VerifyStarted => "verify_started",
            Self::RestoreChecked => "restore_checked",
            Self::Pruned => "pruned",
        }
    }
}

impl BackupRunEvent {
    #[must_use]
    pub(crate) const fn kind(&self) -> BackupRunEventKind {
        match self {
            Self::DumpWritten { .. } => BackupRunEventKind::DumpWritten,
            Self::StepFailed { .. } => BackupRunEventKind::StepFailed,
            Self::VerifyStarted => BackupRunEventKind::VerifyStarted,
            Self::RestoreChecked { .. } => BackupRunEventKind::RestoreChecked,
            Self::Pruned { .. } => BackupRunEventKind::Pruned,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a backup run that is {} does not take {event:?}", .current.as_str())]
pub struct BackupRunError {
    pub(crate) current: BackupRunState,
    pub(crate) event: BackupRunEventKind,
}

/// The next state, or the refusal that names the state and the event.
///
/// # Errors
/// [`BackupRunError`] when `current` does not take `event`.
pub(crate) fn step(current: BackupRun, event: BackupRunEvent) -> Result<BackupRun, BackupRunError> {
    let refused = BackupRunError {
        current: current.state(),
        event: event.kind(),
    };
    let next = match event {
        BackupRunEvent::DumpWritten { bytes, sha256, at } => {
            dump_written(current, bytes, sha256, at)
        }
        BackupRunEvent::StepFailed { failure } => step_failed(current, failure),
        BackupRunEvent::VerifyStarted => verify_started(current),
        BackupRunEvent::RestoreChecked { at } => restore_checked(current, at),
        BackupRunEvent::Pruned { at } => pruned(current, at),
    };
    next.ok_or(refused)
}

fn dump_written(
    current: BackupRun,
    bytes: u64,
    sha256: Sha256Hex,
    at: Timestamp,
) -> Option<BackupRun> {
    match current {
        BackupRun::Running { path } => Some(BackupRun::Created {
            dump: DumpFile {
                path,
                bytes,
                sha256,
            },
            created_at: at,
        }),
        BackupRun::Created { .. }
        | BackupRun::Verifying { .. }
        | BackupRun::Verified { .. }
        | BackupRun::VerifyFailed { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => None,
    }
}

fn step_failed(current: BackupRun, failure: String) -> Option<BackupRun> {
    match current {
        BackupRun::Running { .. } => Some(BackupRun::DumpFailed { failure }),
        BackupRun::Verifying { dump, created_at } => Some(BackupRun::VerifyFailed {
            dump,
            created_at,
            failure,
        }),
        BackupRun::Created { .. }
        | BackupRun::Verified { .. }
        | BackupRun::VerifyFailed { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => None,
    }
}

fn verify_started(current: BackupRun) -> Option<BackupRun> {
    match current {
        BackupRun::Created { dump, created_at }
        | BackupRun::Verified {
            dump, created_at, ..
        }
        | BackupRun::VerifyFailed {
            dump, created_at, ..
        } => Some(BackupRun::Verifying { dump, created_at }),
        BackupRun::Running { .. }
        | BackupRun::Verifying { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => None,
    }
}

fn restore_checked(current: BackupRun, at: Timestamp) -> Option<BackupRun> {
    match current {
        BackupRun::Verifying { dump, created_at } => Some(BackupRun::Verified {
            dump,
            created_at,
            verified_at: at,
        }),
        BackupRun::Running { .. }
        | BackupRun::Created { .. }
        | BackupRun::Verified { .. }
        | BackupRun::VerifyFailed { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => None,
    }
}

fn pruned(current: BackupRun, at: Timestamp) -> Option<BackupRun> {
    match current {
        BackupRun::Created { dump, created_at }
        | BackupRun::Verified {
            dump, created_at, ..
        }
        | BackupRun::VerifyFailed {
            dump, created_at, ..
        } => Some(BackupRun::Pruned {
            dump,
            created_at,
            pruned_at: at,
        }),
        BackupRun::Running { .. }
        | BackupRun::Verifying { .. }
        | BackupRun::DumpFailed { .. }
        | BackupRun::Pruned { .. } => None,
    }
}
