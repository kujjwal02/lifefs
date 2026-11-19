//! Moves a note into place in one rename, so a sync tool never sees a half-written note, and syncs
//! the folder so the rename survives power loss.

use std::io::Write as _;
use std::path::Path;

use crate::error::ProjectorError;

/// Writes `contents` to a hidden staging file next to `note_path`, syncs it, runs `check_before_rename`,
/// renames it over `note_path` and syncs the folder. Staging in the same folder keeps the rename on one volume.
pub(crate) fn write(
    note_path: &Path,
    contents: &str,
    check_before_rename: impl FnOnce() -> Result<(), ProjectorError>,
) -> Result<(), ProjectorError> {
    let write_error = |source| ProjectorError::WriteNote {
        path: note_path.to_path_buf(),
        source,
    };
    let note_folder = note_path
        .parent()
        .ok_or_else(|| write_error(std::io::Error::other("note path has no folder")))?;
    create_folder_durably(note_folder).map_err(write_error)?;

    let mut staged = tempfile::Builder::new()
        .prefix(".")
        .suffix(".tmp")
        .tempfile_in(note_folder)
        .map_err(write_error)?;
    staged.write_all(contents.as_bytes()).map_err(write_error)?;
    // Staging files are private (0600); a note gets the usual mode.
    #[cfg(unix)]
    staged
        .as_file()
        .set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .map_err(write_error)?;
    staged.as_file().sync_all().map_err(write_error)?;
    check_before_rename()?;
    staged
        .persist(note_path)
        .map_err(|error| write_error(error.error))?;
    sync_folder(note_folder).map_err(write_error)
}

/// Renames the note at `from` to `to` and syncs both folders, so the note is under exactly one
/// name at every moment. A file at `to` is never replaced: it is not this note.
pub(crate) fn move_note(from: &Path, to: &Path) -> Result<(), ProjectorError> {
    let write_error = |source| ProjectorError::WriteNote {
        path: to.to_path_buf(),
        source,
    };
    if to.exists() {
        return Err(write_error(std::io::Error::from(
            std::io::ErrorKind::AlreadyExists,
        )));
    }
    let to_folder = to
        .parent()
        .ok_or_else(|| write_error(std::io::Error::other("note path has no folder")))?;
    create_folder_durably(to_folder).map_err(write_error)?;
    std::fs::rename(from, to).map_err(write_error)?;
    sync_folder(to_folder).map_err(write_error)?;
    match from.parent() {
        Some(from_folder) if from_folder != to_folder => {
            sync_folder(from_folder).map_err(write_error)
        }
        Some(_) | None => Ok(()),
    }
}

// A new month folder survives power loss only once its parent's entry is on disk too.
fn create_folder_durably(folder: &Path) -> std::io::Result<()> {
    let missing: Vec<&Path> = folder
        .ancestors()
        .take_while(|path| !path.exists())
        .collect();
    std::fs::create_dir_all(folder)?;
    for created in missing.into_iter().rev() {
        if let Some(parent) = created.parent() {
            sync_folder(parent)?;
        }
    }
    Ok(())
}

// A rename or a new entry is durable only once the folder is on disk.
fn sync_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::File::open(folder)?.sync_all()
}
