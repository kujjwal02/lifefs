//! Errors of the Drive client and of an archive, verify, restore or erase run. No message holds a
//! token, a Drive id, a path or a file name: a call folder name can hold a meeting title.

use std::path::PathBuf;

use lifefs_core::MediaRole;

/// From mc `DriveError`.
#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    /// Clears by itself; the caller may try again later. The client already retried it.
    #[error("Google Drive could not be reached: {message}")]
    Network { message: String },
    #[error("the Google account needs to sign in again with Drive access")]
    SignInAgain,
    /// Drive refused the access token, and refused the one the token source renewed too, the
    /// token source gave no new token, or the token was blank. The caller runs again later;
    /// files Drive already holds are not sent twice.
    #[error("the Google Drive access token ran out")]
    AccessTokenExpired,
    #[error("the Google Drive is full")]
    QuotaExceeded,
    #[error("Google Drive has no {what}")]
    NotFound { what: &'static str },
    /// Drive empties the trash after 30 days, so a trashed file is no copy to rely on.
    #[error("a Drive file of the call is in the trash")]
    Trashed,
    /// Drive holds no byte at the start of the requested range: the range starts past the end.
    #[error("the requested byte range starts past the end of the Google Drive file")]
    RangeNotSatisfiable {
        /// Drive's `Content-Range` (`bytes */<size>`), for the 416 the stream route sends on.
        /// Absent when Drive sent none.
        content_range: Option<String>,
    },
    /// Drive sent an id, a SHA-256 or a header that is no valid one; nothing is built from it.
    #[error("Google Drive sent a {field} that is not valid")]
    MalformedReply { field: &'static str },
    #[error("Google Drive refused the request: {message}")]
    Other { message: String },
}

impl DriveError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Network { .. } => "drive.network",
            Self::SignInAgain => "drive.sign_in_again",
            Self::AccessTokenExpired => "drive.access_token_expired",
            Self::QuotaExceeded => "drive.quota_exceeded",
            Self::NotFound { .. } => "drive.not_found",
            Self::Trashed => "drive.trashed",
            Self::RangeNotSatisfiable { .. } => "drive.range_not_satisfiable",
            Self::MalformedReply { .. } => "drive.malformed_reply",
            Self::Other { .. } => "drive.other",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error(transparent)]
    Drive(#[from] DriveError),
    /// `path` is for the owner's screen only; the message leaves it out.
    #[error("could not use a local file: {source}")]
    LocalFile {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The manifest or receipt names a path that leaves the call folder.
    #[error("a manifest or receipt path does not stay inside the call folder")]
    PathOutsideFolder,
    /// The local file changed after finalize wrote the manifest. No receipt names it.
    #[error("{field} of the local {role} file does not match the manifest")]
    LocalMismatch {
        role: MediaRole,
        field: &'static str,
    },
    /// The copy at Drive, or a download of it, differs from the manifest or receipt. `actual` is
    /// "none" when Drive reports no value.
    #[error("{field} of a file at Drive does not match: expected {expected}, got {actual}")]
    VerificationFailed {
        field: &'static str,
        expected: String,
        actual: String,
    },
    /// A restore found a different file at the target path. It is left as it is.
    #[error("a local file exists with other content; the restore did not replace it")]
    LocalFileDiffers { path: PathBuf },
    /// A receipt lets the purge delete the call folder, so a manifest without the call's video
    /// or mixed audio must never produce one.
    #[error("the manifest lists no call video and no mixed audio; nothing was archived")]
    NoCallMedia,
    /// A receipt that misses a manifest file, or names it with other bytes, proves no copy of
    /// that file.
    #[error("the receipt does not name every manifest file with its size and SHA-256")]
    ReceiptIncomplete,
    /// Another archive, restore or erase run holds the call folder's `archive.lock`.
    #[error("another archive, restore or erase run works on the call folder")]
    Busy,
    /// An erase refuses a folder that is no call folder, so it never removes another folder.
    #[error("the folder to erase is not a call folder")]
    NotACallFolder,
    /// The Drive folder is not in the client's Drive, and nothing names the account that holds
    /// it, so a missing folder proves no erase.
    #[error("the Drive folder is not in this account's Drive, and no record names its account")]
    HolderUnknown,
}

/// The log fields of an [`ArchiveError`]: `error.kind` and, when one file is at fault, the
/// file's role. A log line uses these, never the error's `Debug` or the path it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLogFields {
    pub error_kind: &'static str,
    pub media_role: Option<MediaRole>,
}

impl ArchiveError {
    #[must_use]
    pub const fn log_fields(&self) -> ArchiveLogFields {
        let (error_kind, media_role) = match self {
            Self::Drive(drive) => (drive.kind(), None),
            Self::LocalFile { .. } => ("archive.local_file", None),
            Self::PathOutsideFolder => ("archive.path_outside_folder", None),
            Self::LocalMismatch { role, .. } => ("archive.local_mismatch", Some(*role)),
            Self::VerificationFailed { .. } => ("archive.verification_failed", None),
            Self::LocalFileDiffers { .. } => ("archive.local_file_differs", None),
            Self::NoCallMedia => ("archive.no_call_media", None),
            Self::ReceiptIncomplete => ("archive.receipt_incomplete", None),
            Self::Busy => ("archive.busy", None),
            Self::NotACallFolder => ("archive.not_a_call_folder", None),
            Self::HolderUnknown => ("archive.holder_unknown", None),
        };
        ArchiveLogFields {
            error_kind,
            media_role,
        }
    }

    pub(crate) fn local_file(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Self + '_ {
        move |source| Self::LocalFile {
            path: path.to_owned(),
            source,
        }
    }
}
