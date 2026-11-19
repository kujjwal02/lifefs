//! Errors of the Drive client and of an archive or restore run. No message carries a token.

use std::path::PathBuf;

/// From mc `DriveError`. Messages name Drive ids and local paths, never file content.
#[derive(Debug, thiserror::Error)]
pub enum DriveError {
    /// Clears by itself; the caller may try again later.
    #[error("Google Drive could not be reached: {message}")]
    Network { message: String },
    #[error("the Google account needs to sign in again with Drive access")]
    SignInAgain,
    /// The client holds a short-lived access token and no refresh token. The caller gets a new
    /// token and runs again; files Drive already holds are not sent twice.
    #[error("the Google Drive access token ran out")]
    AccessTokenExpired,
    #[error("the Google Drive is full")]
    QuotaExceeded,
    #[error("Google Drive has no {what}")]
    NotFound { what: String },
    /// Drive empties the trash after 30 days, so a trashed file is no copy to rely on.
    #[error("Drive file {file_id} is in the trash")]
    Trashed { file_id: String },
    #[error("Google Drive refused the request: {message}")]
    Other { message: String },
}

impl DriveError {
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Network { .. } | Self::AccessTokenExpired => true,
            Self::SignInAgain
            | Self::QuotaExceeded
            | Self::NotFound { .. }
            | Self::Trashed { .. }
            | Self::Other { .. } => false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error(transparent)]
    Drive(#[from] DriveError),
    #[error("could not use local file {path}: {source}")]
    LocalFile {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The manifest or receipt names a path that leaves the call folder.
    #[error("{relative_path} is not a path inside the call folder")]
    PathOutsideFolder { relative_path: String },
    /// The local file changed after finalize wrote the manifest. Nothing was uploaded for it.
    #[error("{field} of local file {relative_path} does not match the manifest")]
    LocalMismatch {
        relative_path: String,
        field: &'static str,
    },
    /// The copy at Drive, or a download of it, differs from the manifest or receipt. `actual` is
    /// "none" when Drive reports no value.
    #[error(
        "{field} of {relative_path} at Drive does not match: expected {expected}, got {actual}"
    )]
    VerificationFailed {
        relative_path: String,
        field: &'static str,
        expected: String,
        actual: String,
    },
    /// A restore found a different file at the target path. It is left as it is.
    #[error("{path} exists with other content; the restore did not replace it")]
    LocalFileDiffers { path: PathBuf },
}

impl ArchiveError {
    pub(crate) fn local_file(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Self + '_ {
        move |source| Self::LocalFile {
            path: path.to_owned(),
            source,
        }
    }
}
