//! The claim file beside the data folder. A server holds an exclusive lock on it from before its
//! Postgres starts until after it stops, and the OS drops the lock when the process ends, crash
//! included. A second server waits for it, so two servers never drive one Postgres: one that
//! still stops after an app crash would otherwise stop the new server's Postgres.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CLAIM_FILE_NAME: &str = "server.claim";
/// A stopping server finishes its requests and stops Postgres in seconds; a claim held past
/// this belongs to a server that runs.
const CLAIM_WAIT: Duration = Duration::from_secs(60);
const CLAIM_CHECK_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("the claim file {path}: {source}")]
    File {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("another lifefs server holds {path}; stop it, then start this one again")]
    HeldElsewhere { path: PathBuf },
}

/// Waits up to a minute for the claim in `folder` and returns it held.
///
/// # Errors
///
/// `ClaimError` when the file cannot be opened or another server keeps it.
pub(crate) async fn wait(folder: &Path) -> Result<File, ClaimError> {
    let path = folder.join(CLAIM_FILE_NAME);
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|source| ClaimError::File {
            path: path.clone(),
            source,
        })?;
    let deadline = Instant::now() + CLAIM_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                tokio::time::sleep(CLAIM_CHECK_EVERY).await;
            }
            Err(TryLockError::WouldBlock) => return Err(ClaimError::HeldElsewhere { path }),
            Err(TryLockError::Error(source)) => return Err(ClaimError::File { path, source }),
        }
    }
}
