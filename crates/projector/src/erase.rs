//! Deletes a note or an export file lifefs wrote, for the purge of a deleted meeting
//! (decision 65), and a note meeting-capture wrote for an imported one. The caller passes a
//! path the store recorded for the meeting.

use std::io::ErrorKind;
use std::path::Path;

use sha2::{Digest as _, Sha256};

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

/// What [`erase_owned_file`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnedFileErasure {
    Erased,
    /// No file at the path.
    Missing,
    /// The file holds a version nobody recorded writing, such as the owner's own note at a
    /// path that a changed vault folder now names. It stays.
    NotOurs,
}

/// Removes the file at `path` only when its whole-file SHA-256 is one of `known_sha256s`.
///
/// # Errors
/// [`ProjectorError::EraseNote`] when the path is not absolute or the file cannot be read or
/// removed.
pub fn erase_owned_file(
    path: &Path,
    known_sha256s: &[[u8; 32]],
) -> Result<OwnedFileErasure, ProjectorError> {
    let failed = |source| ProjectorError::EraseNote {
        path: path.to_path_buf(),
        source,
    };
    if !path.is_absolute() {
        return Err(failed(std::io::Error::from(ErrorKind::InvalidInput)));
    }
    let contents = match std::fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(OwnedFileErasure::Missing),
        Err(source) => return Err(failed(source)),
    };
    let sha256: [u8; 32] = Sha256::digest(&contents).into();
    if !known_sha256s.contains(&sha256) {
        return Ok(OwnedFileErasure::NotOurs);
    }
    erase_file(path).map(|()| OwnedFileErasure::Erased)
}
