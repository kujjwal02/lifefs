//! Keeps the extension folder Chrome loads unpacked in step with the installed app. The release
//! bundle carries the built extension as a resource. At launch the app copies it to
//! `<data_dir>/extension/` and stamps its manifest with the app's version. Chrome installs an
//! extension from outside the Web Store only unpacked, so the user loads that folder once. After
//! an app update the native host names the folder's new version in `welcome`, and the extension
//! reloads itself from it.
//! Behaviour from meeting-capture `crates/app/src/meet_extension.rs:1-4,46-125` at 9ea7e3a.
//!
//! A dev build copies nothing: `just dev` loads the extension from the source checkout.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use lifefs_native_host::{EXTENSION_FOLDER, folder_version};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Manager as _};

use crate::log;
use crate::state::DesktopState;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const MANIFEST_FILE: &str = "manifest.json";
/// The built extension inside the bundle's resources. `tauri.release.conf.json` puts it there.
const BUNDLED_FOLDER: &str = "extension";

/// The one copy into the data folder at a time. The launch copy and a click on "Show in Finder"
/// can overlap, and each deletes the other's staging folder.
#[derive(Debug, Default)]
pub struct FolderCopy {
    running: Mutex<()>,
}

/// When the data folder's copy is replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recopy {
    /// Repairs a folder with missing files.
    Always,
    /// An app update or downgrade changed the version. The host and the extension speak one
    /// protocol version, so the folder follows the app in both directions.
    WhenVersionDiffers,
}

/// Why the data folder holds no current copy.
#[derive(Debug, thiserror::Error)]
pub enum CopyFailure {
    #[error("the app bundle holds no extension")]
    NotBundled,
    #[error("the bundled extension did not copy")]
    Copy(#[source] io::Error),
    #[error("the copied manifest did not take the app's version")]
    Stamp(#[source] io::Error),
    #[error("the new copy did not replace the folder")]
    Swap(#[source] io::Error),
}

impl CopyFailure {
    /// The `error.kind` code of the failed step.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::NotBundled => "extension.not_bundled",
            Self::Copy(_) => "extension.copy_failed",
            Self::Stamp(_) => "extension.stamp_failed",
            Self::Swap(_) => "extension.swap_failed",
        }
    }
}

/// The folder Chrome loads, inside the app's data folder.
#[must_use]
pub fn data_folder(app: &AppHandle) -> PathBuf {
    data_dir(app).join(EXTENSION_FOLDER)
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<DesktopState>().dirs().data_dir().to_path_buf()
}

/// Copies the bundled extension into the data folder when that folder holds another version.
pub fn start(app: &AppHandle) {
    if cfg!(debug_assertions) {
        tracing::info!("dev build: the extension loads from the source checkout");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(failure) = copy_bundled(&app, Recopy::WhenVersionDiffers) {
            log::error(
                failure.kind(),
                "the bundled extension is not in the data folder",
            );
        }
    });
}

/// Puts the bundled extension into the data folder and returns that folder.
///
/// # Errors
///
/// A `CopyFailure` naming the step that failed. The folder Chrome loads is then unchanged.
pub fn copy_bundled(app: &AppHandle, recopy: Recopy) -> Result<PathBuf, CopyFailure> {
    let copy = app.state::<FolderCopy>();
    let _running = copy.running.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = data_folder(app);
    match recopy {
        Recopy::Always => {}
        Recopy::WhenVersionDiffers => {
            // A missing or unreadable manifest reads as no version, which copies a fresh folder.
            if folder_version(&data_dir(app)).as_deref() == Some(APP_VERSION) {
                return Ok(folder);
            }
        }
    }
    let bundled = bundled_folder(app).ok_or(CopyFailure::NotBundled)?;
    // Chrome reads the folder whenever the worker starts, so the new copy is written beside it
    // and swapped in whole.
    let staging = folder.with_extension("new");
    remove_folder(&staging).map_err(CopyFailure::Copy)?;
    copy_folder(&bundled, &staging).map_err(CopyFailure::Copy)?;
    stamp_version(&staging.join(MANIFEST_FILE)).map_err(CopyFailure::Stamp)?;
    swap_in(&staging, &folder).map_err(CopyFailure::Swap)?;
    tracing::info!(
        file.directory = %folder.display(),
        "the bundled extension is in the data folder"
    );
    Ok(folder)
}

/// Whether the app bundle holds the built extension, which `copy_bundled` can put back.
#[must_use]
pub fn is_bundled(app: &AppHandle) -> bool {
    bundled_folder(app).is_some()
}

fn bundled_folder(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .resolve(BUNDLED_FOLDER, BaseDirectory::Resource)
        .ok()
        .filter(|bundled| bundled.join(MANIFEST_FILE).is_file())
}

fn stamp_version(manifest: &Path) -> io::Result<()> {
    let text = std::fs::read(manifest)?;
    let mut document: serde_json::Value = serde_json::from_slice(&text)?;
    let fields = document
        .as_object_mut()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "manifest is not an object"))?;
    fields.insert("version".to_owned(), APP_VERSION.into());
    std::fs::write(manifest, serde_json::to_vec_pretty(&document)?)
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Replaces `folder` with `staging`. With a folder already there, the two names trade places in
/// one system call, so Chrome finds the whole old copy or the whole new one and never a missing
/// or half-written folder. The old copy then sits under the staging name and is deleted.
fn swap_in(staging: &Path, folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        return std::fs::rename(staging, folder);
    }
    trade_places(staging, folder)?;
    if remove_folder(staging).is_err() {
        // The new copy is in place; the next copy deletes the leftover first.
        log::warn(
            "extension.old_copy_kept",
            "the replaced extension folder was not deleted",
        );
    }
    Ok(())
}

#[cfg(unix)]
fn trade_places(staging: &Path, folder: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, staging, CWD, folder, RenameFlags::EXCHANGE).map_err(io::Error::from)
}

#[cfg(not(unix))]
fn trade_places(_staging: &Path, _folder: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "lifefs ships for macOS only",
    ))
}

fn remove_folder(folder: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
