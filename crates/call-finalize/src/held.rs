//! The call job's hold on its folder (`stem_writer::HeldFolder`), from its repair to its archive,
//! so a user Stop's cut never shortens a file a step reads. A cut that finds the folder held
//! stays in `stop_cuts.json`, and the job runs it at its next repair, before its next read.

use std::path::Path;
use std::time::Duration;

use stem_writer::HeldFolder;

use crate::FinalizeError;

/// How long a job waits for the folder. A Stop's cut holds it for seconds, and one host runs
/// one job at a time, so a longer hold is a cut that hangs.
const HOLD_WAIT: Duration = Duration::from_secs(60);

/// Holds `folder`, waiting up to `HOLD_WAIT` for a cut that holds it.
///
/// # Errors
///
/// `Busy` when a holder kept it for the whole wait, or `Io` when the lock file fails.
pub fn hold_folder(folder: &Path) -> Result<HeldFolder, FinalizeError> {
    HeldFolder::take_within(folder, HOLD_WAIT)
        .map_err(|source| FinalizeError::Io {
            path: folder.to_path_buf(),
            source,
        })?
        .ok_or(FinalizeError::Busy)
}

/// Whether the folder's media changed after `call.mp4` was written from it, as by a Stop's cut
/// that ran after the mux. Such a `call.mp4` may hold media from after the Stop.
#[must_use]
pub fn has_media_newer_than_call_file(held: &HeldFolder) -> bool {
    crate::record::changed_since_written(held.folder())
}
