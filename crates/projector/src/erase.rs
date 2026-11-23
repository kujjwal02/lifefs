//! Deletes a note or an export file lifefs wrote, for the purge of a deleted meeting
//! (decision 65). The caller passes a path the store recorded for the meeting. Notes
//! meeting-capture wrote are never deleted (decision 101).

use std::io::ErrorKind;
use std::path::Path;

use crate::ProjectorError;

/// Removes the file at `path`. A missing file is no error: the owner removed it, or a purge
/// that stopped midway removed it, and the purge runs again.
///
/// # Errors
/// [`ProjectorError::EraseNote`] when the path is not absolute or the file cannot be removed.
pub fn erase_file(path: &Path) -> Result<(), ProjectorError> {
    if !path.is_absolute() {
        return Err(ProjectorError::EraseNote {
            path: path.to_path_buf(),
            source: std::io::Error::from(ErrorKind::InvalidInput),
        });
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ProjectorError::EraseNote {
            path: path.to_path_buf(),
            source,
        }),
    }
}
