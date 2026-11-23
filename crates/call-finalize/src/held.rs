//! The folder's finalize lock, held by whatever reads the call folder's media or cuts it. The
//! call job holds it from its repair to its archive, so a user Stop's cut never shortens a file
//! a step reads. A cut that finds it held stays in `stop_cuts.json`, and the job runs it at its
//! next repair, before its next read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use stem_writer::FolderLock;

use crate::FinalizeError;

const LOCK_FILE_NAME: &str = "finalize.lock";

/// How long a run waits for another to let go of the folder. A Stop's cut holds it for seconds,
/// so a longer hold is a call job, which the queue runs one at a time.
const LOCK_WAIT: Duration = Duration::from_secs(300);

/// The call folder, held until dropped. One process holds it at a time.
pub struct HeldFolder {
    folder: PathBuf,
    _lock: FolderLock,
}

impl HeldFolder {
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Whether the folder's media changed after `call.mp4` was written from it, as by a Stop's
    /// cut that ran after the mux. Such a `call.mp4` may hold media from after the Stop.
    #[must_use]
    pub fn has_media_newer_than_call_file(&self) -> bool {
        crate::record::changed_since_written(&self.folder)
    }
}

/// Holds `folder`, waiting up to `LOCK_WAIT` for another holder.
///
/// # Errors
///
/// `Busy` when another holder kept it for the whole wait, or `Io` when the lock file fails.
pub fn hold_folder(folder: &Path) -> Result<HeldFolder, FinalizeError> {
    FolderLock::take_within(folder, LOCK_FILE_NAME, LOCK_WAIT)
        .map_err(|source| lock_error(folder, source))?
        .map(|lock| held(folder, lock))
        .ok_or(FinalizeError::Busy)
}

/// Holds `folder` when no one else does, with no wait.
///
/// # Errors
///
/// `Io` when the lock file fails.
pub fn try_hold_folder(folder: &Path) -> Result<Option<HeldFolder>, FinalizeError> {
    FolderLock::try_take(folder, LOCK_FILE_NAME)
        .map(|lock| lock.map(|lock| held(folder, lock)))
        .map_err(|source| lock_error(folder, source))
}

fn held(folder: &Path, lock: FolderLock) -> HeldFolder {
    HeldFolder {
        folder: folder.to_path_buf(),
        _lock: lock,
    }
}

fn lock_error(folder: &Path, source: std::io::Error) -> FinalizeError {
    FinalizeError::Io {
        path: folder.join(LOCK_FILE_NAME),
        source,
    }
}
