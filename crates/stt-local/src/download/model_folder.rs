//! A model's files in the models directory: the partial download, the install lock and the
//! published folder.

use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use super::{InstallError, safe_relative};
use crate::catalogue::{Model, ModelId};

/// Accept a resumable partial download, or remove one longer than its expected size.
pub(super) fn resumable(partial: &Path, size: u64) -> Result<(), InstallError> {
    if let Ok(meta) = fs::symlink_metadata(partial) {
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(InstallError::UnsafePath);
        }
        if meta.len() > size {
            fs::remove_file(partial)?;
        }
    }
    Ok(())
}

/// Opens the partial download for writing: at its end when `append`, emptied otherwise.
pub(super) fn open_partial(partial: &Path, append: bool) -> Result<File, InstallError> {
    Ok(OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .mode(0o600)
        .open(partial)?)
}

/// Move a complete staging folder into place; never replaces an installed model.
pub(super) fn publish(root: &Path, stage: &Path, model: &Model) -> Result<PathBuf, InstallError> {
    let destination = root.join(safe_relative(model.id.as_str())?);
    if destination.exists() {
        return Err(InstallError::Busy);
    }
    fs::rename(stage, &destination)?;
    File::open(root)?.sync_all()?;
    Ok(destination)
}

fn lock_path(root: &Path, id: ModelId) -> PathBuf {
    root.join(format!(".{}.lock", id.as_str()))
}

pub(super) fn lock_model(root: &Path, id: ModelId) -> Result<File, InstallError> {
    let path = lock_path(root, id);
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
        return Err(InstallError::UnsafePath);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    fs2::FileExt::try_lock_exclusive(&file).map_err(|_| InstallError::Busy)?;
    Ok(file)
}

/// Remove a published folder only when it passes the installation path checks.
pub(super) fn remove_installed(root: &Path, model: &Model) -> Result<(), InstallError> {
    if let Some(folder) = installed_folder(root, model)? {
        fs::remove_dir_all(folder)?;
    } else {
        let destination = root.join(safe_relative(model.id.as_str())?);
        if fs::symlink_metadata(&destination)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        {
            let canonical = destination.canonicalize()?;
            if !canonical.starts_with(root.canonicalize()?) {
                return Err(InstallError::UnsafePath);
            }
            fs::remove_dir_all(destination)?;
        }
    }
    Ok(())
}

/// Whether some process holds the install lock of `id` now. Creates nothing. No lock file
/// means no install runs.
///
/// # Errors
///
/// Returns `UnsafePath` when the lock path is not a file, and `Io` when it does not read.
pub(crate) fn is_install_running(root: &Path, id: ModelId) -> Result<bool, InstallError> {
    let path = lock_path(root, id);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(InstallError::UnsafePath),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let file = OpenOptions::new().read(true).open(path)?;
    // A lock taken here is released when `file` drops at the end of this function.
    Ok(fs2::FileExt::try_lock_exclusive(&file).is_err())
}

/// The validated folder of an installed model, or `None`. Symlinks are never installations.
pub(crate) fn installed_folder(
    root: &Path,
    model: &Model,
) -> Result<Option<PathBuf>, InstallError> {
    let destination = root.join(safe_relative(model.id.as_str())?);
    let metadata = match fs::symlink_metadata(&destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(InstallError::UnsafePath);
    }
    let canonical = destination.canonicalize()?;
    if !canonical.starts_with(root.canonicalize()?) {
        return Err(InstallError::UnsafePath);
    }
    for expected in &model.files {
        let file = destination.join(safe_relative(expected)?);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // A symlink, a folder or a path that leaves the model's folder is never an install.
        if !metadata.is_file() || !file.canonicalize()?.starts_with(&canonical) {
            return Err(InstallError::UnsafePath);
        }
        if metadata.len() == 0 {
            return Ok(None);
        }
    }
    Ok(Some(destination))
}
