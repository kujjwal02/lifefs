//! The install lifecycle of one model, and where the desktop reads it. The installer writes each
//! change to `<models dir>/.<id>.state.json`. The Settings pane reads a set with
//! `set_installed`, and the job host asks `installed_files`; both need no prompt and no network.

use crate::{
    catalogue::{ModelCatalogue, ModelId},
    download::{InstallError, installed_folder, is_install_running},
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path, path::PathBuf};

/// Where one model stands on this Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelInstall {
    NotInstalled,
    Downloading {
        received_bytes: u64,
        total_bytes: u64,
    },
    /// The checksum check and the unpacking.
    Verifying,
    Installed,
    Failed {
        failure: InstallFailure,
    },
    /// Stopped before the end. The partial download stays, so the next install resumes it.
    Cancelled,
}

/// Why an install failed, without paths, URLs or response bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallFailure {
    Network,
    /// The checksum or the exact size did not match.
    Integrity,
    DiskSpace,
    /// A path or archive entry outside the model's folder, or an archive past its limits.
    UnsafeFiles,
    /// A file could not be read or written.
    Disk,
    /// The build's catalogue or the installer itself is broken.
    Internal,
}

/// What happened to an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallEvent {
    Started {
        total_bytes: u64,
    },
    BytesReceived {
        received_bytes: u64,
        total_bytes: u64,
    },
    DownloadComplete,
    Published,
    /// The model's files were found complete in the models directory.
    FoundOnDisk,
    Removed,
    Failed(InstallFailure),
    Cancelled,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("install event {event:?} does not apply to a model that is {current:?}")]
pub struct InstallStepError {
    pub current: ModelInstall,
    pub event: InstallEvent,
}

/// The state after `event`. Pure: no clock, no disk.
///
/// # Errors
///
/// Returns `InstallStepError` when the event cannot follow the current state.
pub fn step(
    current: &ModelInstall,
    event: &InstallEvent,
) -> Result<ModelInstall, InstallStepError> {
    let next = match event {
        // A start also follows `Downloading` and `Verifying`: a killed run leaves them behind,
        // and the installer holds the model's lock before it starts.
        InstallEvent::Started { total_bytes } => unless_installed(
            current,
            ModelInstall::Downloading {
                received_bytes: 0,
                total_bytes: *total_bytes,
            },
        ),
        InstallEvent::BytesReceived {
            received_bytes,
            total_bytes,
        } => while_downloading(
            current,
            ModelInstall::Downloading {
                received_bytes: *received_bytes,
                total_bytes: *total_bytes,
            },
        ),
        InstallEvent::DownloadComplete => while_downloading(current, ModelInstall::Verifying),
        InstallEvent::Published => match current {
            ModelInstall::Verifying => Some(ModelInstall::Installed),
            ModelInstall::NotInstalled
            | ModelInstall::Downloading { .. }
            | ModelInstall::Installed
            | ModelInstall::Failed { .. }
            | ModelInstall::Cancelled => None,
        },
        InstallEvent::FoundOnDisk => match current {
            ModelInstall::NotInstalled
            | ModelInstall::Downloading { .. }
            | ModelInstall::Verifying
            | ModelInstall::Installed
            | ModelInstall::Failed { .. }
            | ModelInstall::Cancelled => Some(ModelInstall::Installed),
        },
        InstallEvent::Removed => Some(ModelInstall::NotInstalled),
        // A failure can come before the download starts: an unsafe models folder, a full disk.
        InstallEvent::Failed(failure) => {
            unless_installed(current, ModelInstall::Failed { failure: *failure })
        }
        InstallEvent::Cancelled => match current {
            ModelInstall::Downloading { .. } | ModelInstall::Verifying => {
                Some(ModelInstall::Cancelled)
            }
            ModelInstall::NotInstalled
            | ModelInstall::Installed
            | ModelInstall::Failed { .. }
            | ModelInstall::Cancelled => None,
        },
    };
    next.ok_or(InstallStepError {
        current: *current,
        event: *event,
    })
}

/// `next` unless `current` is `Installed`: an installed model neither starts nor fails.
fn unless_installed(current: &ModelInstall, next: ModelInstall) -> Option<ModelInstall> {
    match current {
        ModelInstall::NotInstalled
        | ModelInstall::Downloading { .. }
        | ModelInstall::Verifying
        | ModelInstall::Failed { .. }
        | ModelInstall::Cancelled => Some(next),
        ModelInstall::Installed => None,
    }
}

/// `next` when `current` is `Downloading`: the events of a running download follow no other
/// state.
fn while_downloading(current: &ModelInstall, next: ModelInstall) -> Option<ModelInstall> {
    match current {
        ModelInstall::Downloading { .. } => Some(next),
        ModelInstall::NotInstalled
        | ModelInstall::Verifying
        | ModelInstall::Installed
        | ModelInstall::Failed { .. }
        | ModelInstall::Cancelled => None,
    }
}

/// Where a model set, such as `ModelId::SPEECH_SET`, stands: `Installed` when
/// `installed_files` finds every model of `ids`, as the job host's loaders do. Otherwise the
/// state of the first one that is not. The English-only Parakeet is in no set, so a Mac that
/// holds it and not Parakeet v3 shows the speech set as not installed: a language only v3
/// covers asks for that install.
#[must_use]
pub fn set_installed(dir: &Path, ids: &[ModelId]) -> ModelInstall {
    ids.iter()
        .map(|id| installed_model(dir, *id))
        .find(|state| *state != ModelInstall::Installed)
        .unwrap_or(ModelInstall::Installed)
}

/// The absolute paths of model `id`'s files, in catalogue order, when all of them are complete
/// on disk below the models directory `dir`. `None` when a file is missing.
///
/// # Errors
///
/// Returns `Catalogue` or `NotInCatalogue` when this build's catalogue is broken, `UnsafePath`
/// when a path leaves the models directory or a file is not a plain file, and `Io` when the
/// folder cannot be read.
pub fn installed_files(dir: &Path, id: ModelId) -> Result<Option<Vec<PathBuf>>, InstallError> {
    let catalogue = ModelCatalogue::pinned()?;
    let model = catalogue
        .model(id)
        .ok_or(InstallError::NotInCatalogue(id))?;
    let files = installed_folder(dir, model)?
        .map(|folder| model.files.iter().map(|file| folder.join(file)).collect());
    Ok(files)
}

/// Where one model stands. `installed_files` decides `Installed`, as it does for the loaders;
/// the state file tells the rest.
#[must_use]
pub fn installed_model(dir: &Path, id: ModelId) -> ModelInstall {
    match installed_files(dir, id) {
        Ok(Some(_)) => return ModelInstall::Installed,
        Ok(None) => {}
        Err(error) => {
            return ModelInstall::Failed {
                failure: error.failure(),
            };
        }
    }
    match read_state(dir, id) {
        // The state file outlived the files it described.
        ModelInstall::Installed | ModelInstall::NotInstalled => ModelInstall::NotInstalled,
        // A killed installer cannot write `Cancelled`; its free lock tells.
        running @ (ModelInstall::Downloading { .. } | ModelInstall::Verifying) => {
            match is_install_running(dir, id) {
                Ok(true) => running,
                Ok(false) => ModelInstall::Cancelled,
                Err(error) => ModelInstall::Failed {
                    failure: error.failure(),
                },
            }
        }
        failed @ ModelInstall::Failed { .. } => failed,
        ModelInstall::Cancelled => ModelInstall::Cancelled,
    }
}

fn state_path(dir: &Path, id: ModelId) -> PathBuf {
    dir.join(format!(".{}.state.json", id.as_str()))
}

/// The state the installer wrote last, or `NotInstalled` when it wrote none.
pub(crate) fn read_state(dir: &Path, id: ModelId) -> ModelInstall {
    match fs::read(state_path(dir, id)) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(ModelInstall::Failed {
            failure: InstallFailure::Disk,
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ModelInstall::NotInstalled,
        Err(_) => ModelInstall::Failed {
            failure: InstallFailure::Disk,
        },
    }
}

/// Replaces the state file in one rename, so a reader never sees half of it.
pub(crate) fn write_state(dir: &Path, id: ModelId, state: ModelInstall) -> std::io::Result<()> {
    let mut staged = tempfile::Builder::new()
        .prefix(".state-")
        .tempfile_in(dir)?;
    staged.write_all(&serde_json::to_vec(&state).map_err(std::io::Error::other)?)?;
    staged
        .persist(state_path(dir, id))
        .map_err(|error| error.error)?;
    Ok(())
}
