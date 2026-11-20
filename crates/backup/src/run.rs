//! The lifecycle of one backup run: one enum whose variants carry their fields, and a pure
//! `step`. Times come in the events, so `step` reads no clock.
//!
//! | from | event | to |
//! |---|---|---|
//! | `Running` | `DumpWritten` | `Created` |
//! | `Running` | `StepFailed` | `DumpFailed` (final) |
//! | `Created`, `Verified`, `VerifyFailed` | `VerifyStarted` | `Verifying` |
//! | `Verifying` | `RestoreChecked` | `Verified` |
//! | `Verifying` | `StepFailed` | `VerifyFailed` |
//! | `Created`, `Verified`, `VerifyFailed` | `Pruned` | `Pruned` (final) |

use jiff::Timestamp;

use crate::folder::DumpPath;

/// Lowercase hex SHA-256 of a dump file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sha256Hex(String);

/// A stored checksum that is not 64 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("sha256 must be 64 lowercase hex characters")]
pub(crate) struct InvalidSha256;

impl Sha256Hex {
    /// # Errors
    /// [`InvalidSha256`] when `text` is not 64 lowercase hex characters.
    pub(crate) fn parse(text: String) -> Result<Self, InvalidSha256> {
        let is_hex = text.len() == 64
            && text
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character));
        if is_hex {
            Ok(Self(text))
        } else {
            Err(InvalidSha256)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A finished dump file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpFile {
    pub path: DumpPath,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

/// Where a backup run stands, with the facts that state has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupRun {
    /// `pg_dump` writes the partial file beside `path`.
    Running { path: DumpPath },
    /// The file is complete, with its byte count and SHA-256.
    Created {
        dump: DumpFile,
        created_at: Timestamp,
    },
    /// A restore into a scratch database is under way.
    Verifying {
        dump: DumpFile,
        created_at: Timestamp,
    },
    /// The file had its SHA-256, restored, and the restored schema matched the live one.
    Verified {
        dump: DumpFile,
        created_at: Timestamp,
        verified_at: Timestamp,
    },
    /// The verification failed. The file stays, and a verification may start again.
    VerifyFailed {
        dump: DumpFile,
        created_at: Timestamp,
        failure: String,
    },
    /// The dump failed and left no file.
    DumpFailed { failure: String },
    /// Retention deleted the file. The row keeps the dump's facts and its creation time.
    Pruned {
        dump: DumpFile,
        created_at: Timestamp,
        pruned_at: Timestamp,
    },
}

/// The name of a [`BackupRun`] state. Stored as [`BackupRunState::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackupRunState {
    Running,
    Created,
    Verifying,
    Verified,
    VerifyFailed,
    DumpFailed,
    Pruned,
}

/// A stored state name outside the set: the schema and the code disagree.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "backup run state must be one of running, created, verifying, verified, verify_failed, \
     dump_failed, pruned"
)]
pub(crate) struct UnknownBackupRunState;

impl BackupRunState {
    const VARIANTS: [Self; 7] = [
        Self::Running,
        Self::Created,
        Self::Verifying,
        Self::Verified,
        Self::VerifyFailed,
        Self::DumpFailed,
        Self::Pruned,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Created => "created",
            Self::Verifying => "verifying",
            Self::Verified => "verified",
            Self::VerifyFailed => "verify_failed",
            Self::DumpFailed => "dump_failed",
            Self::Pruned => "pruned",
        }
    }

    /// # Errors
    /// [`UnknownBackupRunState`] when `text` names no state.
    pub(crate) fn parse(text: &str) -> Result<Self, UnknownBackupRunState> {
        Self::VARIANTS
            .into_iter()
            .find(|state| state.as_str() == text)
            .ok_or(UnknownBackupRunState)
    }
}

impl BackupRun {
    #[must_use]
    pub const fn state(&self) -> BackupRunState {
        match self {
            Self::Running { .. } => BackupRunState::Running,
            Self::Created { .. } => BackupRunState::Created,
            Self::Verifying { .. } => BackupRunState::Verifying,
            Self::Verified { .. } => BackupRunState::Verified,
            Self::VerifyFailed { .. } => BackupRunState::VerifyFailed,
            Self::DumpFailed { .. } => BackupRunState::DumpFailed,
            Self::Pruned { .. } => BackupRunState::Pruned,
        }
    }

    /// The dump file, in every state after `Running` except `DumpFailed`.
    #[must_use]
    pub const fn dump(&self) -> Option<&DumpFile> {
        match self {
            Self::Created { dump, .. }
            | Self::Verifying { dump, .. }
            | Self::Verified { dump, .. }
            | Self::VerifyFailed { dump, .. }
            | Self::Pruned { dump, .. } => Some(dump),
            Self::Running { .. } | Self::DumpFailed { .. } => None,
        }
    }

    /// The dump file the run writes or wrote, whether or not it is complete.
    #[must_use]
    pub const fn path(&self) -> Option<&DumpPath> {
        match self {
            Self::Running { path } => Some(path),
            Self::Created { dump, .. }
            | Self::Verifying { dump, .. }
            | Self::Verified { dump, .. }
            | Self::VerifyFailed { dump, .. }
            | Self::Pruned { dump, .. } => Some(&dump.path),
            Self::DumpFailed { .. } => None,
        }
    }

    #[must_use]
    pub const fn created_at(&self) -> Option<Timestamp> {
        match self {
            Self::Created { created_at, .. }
            | Self::Verifying { created_at, .. }
            | Self::Verified { created_at, .. }
            | Self::VerifyFailed { created_at, .. }
            | Self::Pruned { created_at, .. } => Some(*created_at),
            Self::Running { .. } | Self::DumpFailed { .. } => None,
        }
    }

    #[must_use]
    pub const fn verified_at(&self) -> Option<Timestamp> {
        match self {
            Self::Verified { verified_at, .. } => Some(*verified_at),
            Self::Running { .. }
            | Self::Created { .. }
            | Self::Verifying { .. }
            | Self::VerifyFailed { .. }
            | Self::DumpFailed { .. }
            | Self::Pruned { .. } => None,
        }
    }

    #[must_use]
    pub const fn pruned_at(&self) -> Option<Timestamp> {
        match self {
            Self::Pruned { pruned_at, .. } => Some(*pruned_at),
            Self::Running { .. }
            | Self::Created { .. }
            | Self::Verifying { .. }
            | Self::Verified { .. }
            | Self::VerifyFailed { .. }
            | Self::DumpFailed { .. } => None,
        }
    }

    /// Why the dump or the last verification failed. Can hold a tool's stderr tail.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        match self {
            Self::VerifyFailed { failure, .. } | Self::DumpFailed { failure } => Some(failure),
            Self::Running { .. }
            | Self::Created { .. }
            | Self::Verifying { .. }
            | Self::Verified { .. }
            | Self::Pruned { .. } => None,
        }
    }
}

pub use crate::run_step::{BackupRunError, BackupRunEventKind};
pub(crate) use crate::run_step::{BackupRunEvent, step};
