//! Removing a model, which needs no network.

use std::{fs, path::Path};

use super::InstallError;
use super::model_folder::{lock_model, remove_installed};
use super::stage::remove_stale_stages;
use crate::{
    catalogue::{ModelCatalogue, ModelId},
    extract::private_dir,
    install_state::{InstallEvent, read_state, step, write_state},
};

/// Remove one model and its partial archive from the models directory.
///
/// # Errors
///
/// Returns `InstallError` when the lock, paths or state file cannot be used.
pub async fn uninstall(id: ModelId, dir: &Path) -> Result<(), InstallError> {
    let model = ModelCatalogue::pinned()?
        .model(id)
        .cloned()
        .ok_or(InstallError::NotInCatalogue(id))?;
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        private_dir(&dir)?;
        let root = dir.canonicalize()?;
        let _lock = lock_model(&root, id)?;
        remove_installed(&root, &model)?;
        remove_stale_stages(&root, id)?;
        let partial = root.join(format!(".{}.part", id.as_str()));
        match fs::symlink_metadata(&partial) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                fs::remove_file(partial)?;
            }
            Ok(_) => return Err(InstallError::UnsafePath),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let current = read_state(&root, id);
        let next = step(&current, &InstallEvent::Removed)?;
        write_state(&root, id, next)?;
        Ok(())
    })
    .await
    .map_err(|_| InstallError::Task)?
}
