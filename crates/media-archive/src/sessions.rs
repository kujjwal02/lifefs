//! Upload sessions kept across runs, so a killed archive run goes on where Drive stands. A
//! session URI is a credential for one upload, so the book is a file of mode 0600 in the call
//! folder, read and written only under the folder's `archive.lock`, and removed once every file
//! of a run is at Drive. A failed run keeps it, so the next run resumes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lifefs_core::{DriveFileId, MediaPath, Sha256Hex};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::error::{ArchiveError, DriveError};
use crate::upload::UploadFile;

const SESSION_BOOK_FILE_NAME: &str = ".archive-sessions.json";
/// Drive's upload host. A session URI anywhere else would receive the call's media.
const UPLOAD_HOST: &str = "www.googleapis.com";

/// A resumable upload session URI that points at Drive over HTTPS.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct SessionUri(Url);

/// The upload id in the query is the credential, so only the host is printed.
impl std::fmt::Debug for SessionUri {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("SessionUri")
            .field(&self.0.host_str())
            .finish()
    }
}

impl SessionUri {
    pub(crate) fn parse(raw: &str) -> Result<Self, DriveError> {
        let refused = || DriveError::Other {
            message: format!("an upload session URI must be https://{UPLOAD_HOST}"),
        };
        let url = Url::parse(raw).map_err(|_| refused())?;
        if url.scheme() != "https" || url.host_str() != Some(UPLOAD_HOST) {
            return Err(refused());
        }
        Ok(Self(url))
    }

    pub(crate) fn as_url(&self) -> &Url {
        &self.0
    }
}

impl TryFrom<String> for SessionUri {
    type Error = DriveError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw)
    }
}

impl From<SessionUri> for String {
    fn from(session: SessionUri) -> Self {
        session.0.into()
    }
}

/// One started upload: its session, the Drive folder it uploads into and the file it was
/// started for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSession {
    pub session_uri: SessionUri,
    pub parent: DriveFileId,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

/// The saved sessions of one call folder, by the file's relative path.
pub(crate) struct SessionBook {
    path: PathBuf,
    sessions: BTreeMap<MediaPath, SavedSession>,
}

impl SessionBook {
    /// The folder's book. An unreadable book counts as empty: each file then starts a new
    /// session, which costs a full send and loses nothing.
    pub(crate) async fn open(folder: &Path) -> Self {
        let path = folder.join(SESSION_BOOK_FILE_NAME);
        let sessions = tokio::fs::read(&path)
            .await
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        Self { path, sessions }
    }

    /// The session started for this exact file in the same Drive folder, when there is one. A
    /// session started under an older call folder would finish the file in the wrong place.
    pub(crate) fn saved(&self, upload: &UploadFile<'_>) -> Option<SessionUri> {
        self.sessions
            .get(upload.relative_path)
            .filter(|saved| {
                saved.parent == *upload.parent
                    && saved.bytes == upload.bytes
                    && saved.sha256 == *upload.sha256
            })
            .map(|saved| saved.session_uri.clone())
    }

    pub(crate) fn save(
        &mut self,
        relative_path: &MediaPath,
        saved: SavedSession,
    ) -> Result<(), ArchiveError> {
        self.sessions.insert(relative_path.clone(), saved);
        self.write()
    }

    pub(crate) fn finish(&mut self, relative_path: &MediaPath) -> Result<(), ArchiveError> {
        if self.sessions.remove(relative_path).is_none() {
            return Ok(());
        }
        self.write()
    }

    /// Drops every saved session, after a run whose every file is at Drive. A file reused from
    /// the folder listing never finishes its session, so this is what removes the book.
    pub(crate) fn clear(&mut self) -> Result<(), ArchiveError> {
        self.sessions.clear();
        self.write()
    }

    fn write(&self) -> Result<(), ArchiveError> {
        if self.sessions.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(ArchiveError::local_file(&self.path)(error)),
            };
        }
        let text = serde_json::to_vec(&self.sessions).map_err(|error| DriveError::Other {
            message: format!("the upload sessions could not be written: {error}"),
        })?;
        write_private(&self.path, &text).map_err(ArchiveError::local_file(&self.path))
    }
}

/// Writes `text` to `path`, readable by the owner alone.
fn write_private(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    // `mode` applies to a new file only; a book left by an older run is narrowed too.
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(text)?;
    file.sync_all()
}
