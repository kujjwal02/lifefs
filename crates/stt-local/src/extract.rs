//! Strict extraction into a fresh private staging directory.

use crate::{
    catalogue::{Artifact, Model},
    download::{InstallError, check_cancel, safe_relative},
};
use bzip2::read::BzDecoder;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use tokio_util::sync::CancellationToken;

pub(crate) fn private_dir(path: &Path) -> Result<(), InstallError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(InstallError::UnsafePath);
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn private_file(path: &Path) -> Result<File, InstallError> {
    // `create_new` never opens an existing file, so a planted link is never followed.
    Ok(OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?)
}

/// Check the download's exact size and SHA-256.
pub(crate) fn verify(
    path: &Path,
    model: &Model,
    cancel: &CancellationToken,
) -> Result<(), InstallError> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() != model.size {
        return Err(InstallError::Integrity);
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 65536];
    loop {
        check_cancel(cancel)?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(buffer.get(..count).ok_or(InstallError::Integrity)?);
    }
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(hex, "{byte:02x}").map_err(|_| InstallError::Integrity)?;
    }
    if hex != model.sha256 {
        return Err(InstallError::Integrity);
    }
    Ok(())
}

pub(crate) fn extract(
    archive: &Path,
    stage: &Path,
    model: &Model,
    cancel: &CancellationToken,
) -> Result<(), InstallError> {
    match &model.artifact {
        Artifact::File { name } => {
            let destination = stage.join(safe_relative(name)?);
            let mut output = private_file(&destination)?;
            copy_cancelled(&mut File::open(archive)?, &mut output, cancel)?;
            output.sync_all()?;
        }
        Artifact::TarBz2 { root } => {
            safe_relative(root)?;
            let mut tar = tar::Archive::new(BzDecoder::new(File::open(archive)?));
            let mut total = 0u64;
            let mut seen = HashSet::new();
            for (index, entry) in tar.entries()?.enumerate() {
                check_cancel(cancel)?;
                if index >= 4096 {
                    return Err(InstallError::ArchiveLimit);
                }
                let mut entry = entry?;
                let raw_path = entry.path()?.into_owned();
                // Official sherpa archives may spell their single root as ./root/.
                let path = raw_path
                    .strip_prefix(".")
                    .unwrap_or(&raw_path)
                    .to_path_buf();
                let name = path.to_str().ok_or(InstallError::UnsafePath)?;
                safe_relative(name)?;
                if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
                    return Err(InstallError::UnsafePath);
                }
                let relative = path
                    .strip_prefix(root)
                    .map_err(|_| InstallError::UnsafePath)?;
                let kind = entry.header().entry_type();
                if !(kind.is_file() || kind.is_dir()) {
                    return Err(InstallError::UnsafePath);
                }
                if relative.as_os_str().is_empty() {
                    if !kind.is_dir() {
                        return Err(InstallError::UnsafePath);
                    }
                    continue;
                }
                let destination = stage.join(relative);
                if kind.is_dir() {
                    private_dir(&destination)?;
                    continue;
                }
                total = total
                    .checked_add(entry.size())
                    .ok_or(InstallError::ArchiveLimit)?;
                if total > model.size.saturating_mul(4) {
                    return Err(InstallError::ArchiveLimit);
                }
                if let Some(parent) = destination.parent() {
                    private_dir(parent)?;
                }
                let mut output = private_file(&destination)?;
                copy_cancelled(&mut entry, &mut output, cancel)?;
                output.sync_all()?;
            }
        }
    }
    settle(stage, model, cancel)
}

/// Check that every required file is in a staging folder, then flush the folder.
fn settle(stage: &Path, model: &Model, cancel: &CancellationToken) -> Result<(), InstallError> {
    for expected in &model.files {
        let metadata = fs::symlink_metadata(stage.join(safe_relative(expected)?))?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(InstallError::Integrity);
        }
    }
    check_cancel(cancel)?;
    File::open(stage)?.sync_all()?;
    Ok(())
}

fn copy_cancelled(
    input: &mut impl Read,
    output: &mut impl Write,
    cancel: &CancellationToken,
) -> Result<(), InstallError> {
    let mut buffer = vec![0; 65536];
    loop {
        check_cancel(cancel)?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        output.write_all(buffer.get(..count).ok_or(InstallError::Integrity)?)?;
    }
}
