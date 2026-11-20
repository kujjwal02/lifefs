//! Whether a capture records a call now, in any call folder beside a job's folder. The archive
//! waits for the end of a live call, as mc's archive readiness did: an upload competes with the
//! call for the uplink.

use std::fs::{File, TryLockError};
use std::path::Path;

use crate::error::DesktopJobError;

/// Whether any call folder in `calls_dir` has its audio lock held. Every capture holds the stem
/// writer's lock for its whole life, and the kernel drops it when the capture dies, so a held
/// lock is a live recording.
///
/// The probe takes a shared lock and drops it at once. The stem writer waits for its lock, so a
/// capture that starts in that instant is not refused.
///
/// # Errors
///
/// Returns `LiveCallProbe` when `calls_dir` or a lock file cannot be read: an unknown answer
/// must not read as no live call.
pub(crate) fn is_call_recording(calls_dir: &Path) -> Result<bool, DesktopJobError> {
    let read_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| DesktopJobError::LiveCallProbe { path, source }
    };
    for entry in std::fs::read_dir(calls_dir).map_err(read_error(calls_dir))? {
        let entry = entry.map_err(read_error(calls_dir))?;
        let lock_path = entry.path().join(stem_writer::LOCK_FILE_NAME);
        // Opened without create: a folder with no lock file never recorded audio.
        let file = match File::open(&lock_path) {
            Ok(file) => file,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => return Err(read_error(&lock_path)(error)),
        };
        match file.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(true),
            Err(TryLockError::Error(error)) => return Err(read_error(&lock_path)(error)),
        }
    }
    Ok(false)
}
