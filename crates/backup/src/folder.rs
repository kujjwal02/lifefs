//! The folder dump files go into, the file names in it, and the file steps: a partial file made
//! 0600 before `pg_dump` writes it, the hash, and the rename that marks a dump complete.
//!
//! A dump is a full plain copy of the store, so the folder is 0700 and each file 0600 (Unix
//! modes: the server runs on macOS and Linux).

use std::fs::Permissions;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;
use uuid::Uuid;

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
}

/// The canonical backup folder, created 0700.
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
pub struct ForeignDumpPath;

fn dump_file_name(id: Uuid) -> String {
    format!("lifefs-{id}.dump")
}

impl BackupFolder {
    /// Creates the folder when missing, sets it to 0700, and resolves it to a canonical path so
    /// a stored file path does not depend on the working folder.
    pub(crate) fn prepare(folder: &Path) -> Result<Self, FolderError> {
        let io = |error: std::io::Error| FolderError::Io(error.kind());
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(FOLDER_MODE)
            .create(folder)
            .map_err(io)?;
        // A folder an earlier version made with the umask is tightened too.
        std::fs::set_permissions(folder, Permissions::from_mode(FOLDER_MODE)).map_err(io)?;
        let path = std::fs::canonicalize(folder).map_err(io)?;
        if path.to_str().is_none() {
            return Err(FolderError::NotUtf8);
        }
        Ok(Self { path })
    }

    pub(crate) fn dump_path(&self, id: Uuid) -> DumpPath {
        let path = self.path.join(dump_file_name(id));
        // `prepare` checked the folder is UTF-8, and the file name is ASCII.
        DumpPath(path.to_string_lossy().into_owned())
    }

    /// Whether `dump` lies directly in this folder.
    pub(crate) fn holds(&self, dump: &DumpPath) -> bool {
        dump.as_path().parent() == Some(self.path.as_path())
    }

    /// Partial files a dead run left in the folder.
    pub(crate) async fn partial_files(&self) -> Result<Vec<PathBuf>, std::io::Error> {
        let mut entries = tokio::fs::read_dir(&self.path).await?;
        let mut partials = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            let is_partial = name.to_str().is_some_and(|name| {
                name.starts_with("lifefs-") && name.ends_with(&format!(".dump{PARTIAL_SUFFIX}"))
            });
            if is_partial {
                partials.push(entry.path());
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
    pub fn parse(text: String, id: Uuid) -> Result<Self, ForeignDumpPath> {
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
