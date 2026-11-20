//! The folder dump files go into, the file names in it, and the file steps: a partial file made
//! 0600 before `pg_dump` writes it, the hash, and the rename that marks a dump complete.
//!
//! A dump is a full plain copy of the store, so the folder is 0700 and each file 0600 (Unix
//! modes: the server runs on macOS and Linux).

use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;
use uuid::Uuid;

use crate::record::BackupRunId;
use crate::run::Sha256Hex;

const FOLDER_MODE: u32 = 0o700;
const DUMP_FILE_MODE: u32 = 0o600;
const HASH_CHUNK_BYTES: usize = 64 * 1024;
const PARTIAL_SUFFIX: &str = ".partial";

/// Why the backup folder cannot be used. Holds no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FolderError {
    #[error("the backup folder could not be created or read: {0:?}")]
    Io(std::io::ErrorKind),
    #[error("the backup folder path is not UTF-8")]
    NotUtf8,
    /// An existing folder is never changed: it may be a folder the owner uses for more.
    #[error("the backup folder allows other accounts in; run chmod 700 on it")]
    OpenToOthers,
}

/// The canonical backup folder, 0700.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BackupFolder {
    path: PathBuf,
}

/// The path of one run's dump file, `<folder>/lifefs-<id>.dump`, as UTF-8 text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpPath(String);

/// A stored file path that does not name the run's own dump file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("file_path must end in lifefs-<id>.dump")]
pub(crate) struct ForeignDumpPath;

fn dump_file_name(id: BackupRunId) -> String {
    format!("lifefs-{id}.dump")
}

impl FolderError {
    /// A closed code for logs.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Io(_) => "folder_io",
            Self::NotUtf8 => "folder_not_utf8",
            Self::OpenToOthers => "folder_open_to_others",
        }
    }
}

impl BackupFolder {
    /// Creates the folder 0700 when missing, refuses an existing one that other accounts can
    /// enter, and resolves it to a canonical path so a stored file path does not depend on the
    /// working folder.
    pub(crate) fn prepare(folder: &Path) -> Result<Self, FolderError> {
        let io = |error: std::io::Error| FolderError::Io(error.kind());
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(FOLDER_MODE)
            .create(folder)
            .map_err(io)?;
        let mode = std::fs::metadata(folder).map_err(io)?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(FolderError::OpenToOthers);
        }
        let path = std::fs::canonicalize(folder).map_err(io)?;
        if path.to_str().is_none() {
            return Err(FolderError::NotUtf8);
        }
        Ok(Self { path })
    }

    pub(crate) fn dump_path(&self, id: BackupRunId) -> DumpPath {
        let path = self.path.join(dump_file_name(id));
        // `prepare` checked the folder is UTF-8, and the file name is ASCII.
        DumpPath(path.to_string_lossy().into_owned())
    }

    /// Whether `dump` lies directly in this folder.
    pub(crate) fn holds(&self, dump: &DumpPath) -> bool {
        dump.as_path().parent() == Some(self.path.as_path())
    }

    /// The partial files in the folder, with the run id each name carries.
    pub(crate) async fn partial_files(
        &self,
    ) -> Result<Vec<(BackupRunId, PathBuf)>, std::io::Error> {
        let mut entries = tokio::fs::read_dir(&self.path).await?;
        let mut partials = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let id = entry.file_name().to_str().and_then(|name| {
                let id = name
                    .strip_prefix("lifefs-")?
                    .strip_suffix(&format!(".dump{PARTIAL_SUFFIX}"))?;
                Uuid::parse_str(id).ok().map(BackupRunId::from_uuid)
            });
            if let Some(id) = id {
                partials.push((id, entry.path()));
            }
        }
        Ok(partials)
    }
}

impl DumpPath {
    /// The stored path of run `id`, checked to name that run's file. A relative path, which an
    /// earlier CLI stored, parses but lies in no [`BackupFolder`], so it is never verified or
    /// pruned.
    ///
    /// # Errors
    /// [`ForeignDumpPath`] when the path names another file.
    pub(crate) fn parse(text: String, id: BackupRunId) -> Result<Self, ForeignDumpPath> {
        let is_own_file = Path::new(&text).file_name().and_then(|name| name.to_str())
            == Some(&dump_file_name(id));
        if is_own_file {
            Ok(Self(text))
        } else {
            Err(ForeignDumpPath)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    /// Where `pg_dump` writes before the rename: a name no restore would pick.
    pub(crate) fn partial_path(&self) -> PathBuf {
        PathBuf::from(format!("{}{PARTIAL_SUFFIX}", self.0))
    }
}

/// Creates the empty partial file 0600, so `pg_dump`, which truncates and keeps the mode, never
/// writes a file another account can read.
pub(crate) async fn create_partial(partial: &Path) -> Result<(), std::io::Error> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true).mode(DUMP_FILE_MODE);
    options.open(partial).await.map(drop)
}

/// Removes a file that may already be gone.
pub(crate) async fn remove_if_present(file: &Path) -> Result<(), std::io::Error> {
    match tokio::fs::remove_file(file).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// The byte count and SHA-256 of `file`.
pub(crate) async fn hash_file(file: &Path) -> Result<(u64, Sha256Hex), std::io::Error> {
    let mut reader = tokio::fs::File::open(file).await?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0_u8; HASH_CHUNK_BYTES];
    let mut bytes: u64 = 0;
    loop {
        let read_bytes = reader.read(&mut chunk).await?;
        if read_bytes == 0 {
            break;
        }
        hasher.update(chunk.get(..read_bytes).unwrap_or_default());
        bytes = bytes.saturating_add(u64::try_from(read_bytes).unwrap_or(u64::MAX));
    }
    let digest = hasher.finalize();
    let hex = digest
        .iter()
        .fold(String::with_capacity(digest.len() * 2), |mut hex, byte| {
            use std::fmt::Write as _;
            // Writing to a String cannot fail.
            let _infallible = write!(hex, "{byte:02x}");
            hex
        });
    // The digest is 32 bytes written as lowercase hex, so the parse cannot refuse it.
    let sha256 = Sha256Hex::parse(hex).map_err(|_| std::io::ErrorKind::InvalidData)?;
    Ok((bytes, sha256))
}
