//! The part of an install after the archive is on disk: verify, unpack, publish.

use std::{
    fs,
    path::{Path, PathBuf},
};

use tokio_util::sync::CancellationToken;

use super::model_folder::{publish, resumable};
use super::{InstallError, check_cancel, safe_relative};
use crate::{
    catalogue::{Model, ModelId},
    extract::{extract, private_dir, verify},
};

/// The archive file an install reads, and who owns it.
pub(super) enum Archive {
    /// The installer's partial download: removed once published, or when it fails its check.
    Downloaded(PathBuf),
    /// The caller's file: never changed.
    CallerFile(PathBuf),
}

impl Archive {
    fn path(&self) -> &Path {
        match self {
            Self::Downloaded(path) | Self::CallerFile(path) => path,
        }
    }

    /// Removes the archive when the installer owns it.
    fn discard(&self) -> std::io::Result<()> {
        match self {
            Self::Downloaded(path) => fs::remove_file(path),
            Self::CallerFile(_) => Ok(()),
        }
    }
}

/// The partial download's path, after the free-space check, emptied when it is too long.
pub(super) async fn partial_download(root: &Path, model: &Model) -> Result<PathBuf, InstallError> {
    let (space_root, metadata) = (root.to_path_buf(), model.clone());
    tokio::task::spawn_blocking(move || {
        safe_relative(metadata.id.as_str())?;
        if fs2::available_space(&space_root)? < metadata.size.saturating_mul(5).div_ceil(2) {
            return Err(InstallError::DiskSpace);
        }
        let partial = space_root.join(format!(".{}.part", metadata.id.as_str()));
        resumable(&partial, metadata.size)?;
        Ok(partial)
    })
    .await
    .map_err(|_| InstallError::Task)?
}

/// The free-space check for an archive already on disk: room for the unpacked model alone.
pub(super) async fn unpack_space(root: &Path, model: &Model) -> Result<(), InstallError> {
    let (space_root, size) = (root.to_path_buf(), model.size);
    tokio::task::spawn_blocking(move || {
        if fs2::available_space(&space_root)? < size.saturating_mul(3).div_ceil(2) {
            return Err(InstallError::DiskSpace);
        }
        Ok(())
    })
    .await
    .map_err(|_| InstallError::Task)?
}

/// Verifies `archive`, unpacks it into a private staging folder and publishes the folder.
pub(super) fn stage_and_publish(
    root: &Path,
    model: &Model,
    archive: &Archive,
    cancel: &CancellationToken,
) -> Result<(), InstallError> {
    if let Err(error) = verify(archive.path(), model, cancel) {
        if !matches!(error, InstallError::Cancelled) {
            archive.discard()?;
        }
        return Err(error);
    }
    remove_stale_stages(root, model.id)?;
    let stage = tempfile::Builder::new()
        .prefix(&stage_prefix(model.id))
        .tempdir_in(root)?;
    private_dir(stage.path())?;
    extract(archive.path(), stage.path(), model, cancel)?;
    check_cancel(cancel)?;
    publish(root, stage.path(), model)?;
    archive.discard()?;
    Ok(())
}

/// `.<id>.install-`, in line with `.<id>.part` and `.<id>.lock`. The dot after the id keeps one
/// model's prefix from starting another's, such as `silero-vad` and a later `silero-vad-v5`.
fn stage_prefix(id: ModelId) -> String {
    format!(".{}.install-", id.as_str())
}

/// A staging folder outlives an install only when its process died, since the folder removes
/// itself on drop. The caller holds the model's install lock, so no live install owns one.
pub(super) fn remove_stale_stages(root: &Path, id: ModelId) -> Result<(), InstallError> {
    let prefix = stage_prefix(id);
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) && entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}
