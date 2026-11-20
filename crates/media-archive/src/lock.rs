//! The call folder's `archive.lock`: one archive, restore, erase or purge run per folder at a
//! time.
//!
//! An OS file lock (`flock` on Unix), so the kernel drops it when its holder dies and a killed
//! run never leaves the folder locked. A run does not wait for another: the job runs again later.
//! The lock is std's `File::try_lock`; the capture crates' `FolderLock` adds a wait loop and a
//! pid line this crate does not need.

use std::fs::{File, TryLockError};
use std::path::Path;

use crate::error::ArchiveError;

const LOCK_FILE_NAME: &str = "archive.lock";

/// Released on drop, or by the kernel when the process dies.
#[derive(Debug)]
pub struct ArchiveLock {
    _file: File,
}

impl ArchiveLock {
    /// Takes the lock in `folder`, which must exist.
    ///
    /// # Errors
    /// [`ArchiveError::Busy`] when another run holds it, [`ArchiveError::LocalFile`] when the lock
    /// file cannot be opened or locked.
    pub fn take(folder: &Path) -> Result<Self, ArchiveError> {
        let path = folder.join(LOCK_FILE_NAME);
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(ArchiveError::local_file(&path))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(ArchiveError::Busy),
            Err(TryLockError::Error(error)) => Err(ArchiveError::local_file(&path)(error)),
        }
    }
}
