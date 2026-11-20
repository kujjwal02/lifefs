//! One job host per queue file. A second host would requeue the first host's running job at its
//! start, and both would run it. The lock is an OS file lock on `<queue>.host.lock`, so a host
//! that dies releases it with no stale file to clean.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use crate::error::DesktopJobError;

/// Held for the host's whole life. Dropping it, or the process ending, releases the queue.
pub(crate) struct HostLock {
    _file: File,
}

impl HostLock {
    /// Takes the queue's host lock. While another host holds it, this waits: the app starts a
    /// new host as soon as the old one exits, and the old one may still be closing.
    ///
    /// # Errors
    ///
    /// Returns `CreateFolder` when the queue's folder cannot be made, or `HostLock` when the
    /// lock file cannot be opened or locked.
    pub(crate) fn take(queue: &Path) -> Result<Self, DesktopJobError> {
        let path = lock_path(queue);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|source| DesktopJobError::CreateFolder {
                path: folder.to_path_buf(),
                source,
            })?;
        }
        let failed = |source| DesktopJobError::HostLock {
            path: path.clone(),
            source,
        };
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(failed)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                log_waiting();
                file.lock().map_err(failed)?;
            }
            Err(TryLockError::Error(source)) => return Err(failed(source)),
        }
        Ok(Self { _file: file })
    }
}

fn lock_path(queue: &Path) -> PathBuf {
    let mut name = queue.as_os_str().to_owned();
    name.push(".host.lock");
    PathBuf::from(name)
}

fn log_waiting() {
    tracing::warn!("another job host holds the queue; waiting for it to exit");
}
