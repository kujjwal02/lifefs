//! The Settings Speech model pane: where the Parakeet speech set and the optional speaker set
//! stand on disk, and an Install button for each. The installer writes its state next to the
//! model, so the pane reads progress there.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_stt_local::{
    ModelCatalogue, ModelId, ModelInstall, install, installed, speaker_models_installed,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;

const BYTES_PER_MEGABYTE: u64 = 1_000_000;

/// The models one Settings row installs. A transcript needs `Speech`; `Speakers` is optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelSet {
    Speech,
    Speakers,
}

impl ModelSet {
    const fn ids(self) -> &'static [ModelId] {
        match self {
            Self::Speech => &ModelId::SPEECH_SET,
            Self::Speakers => &ModelId::SPEAKER_SET,
        }
    }

    /// The catalogue names of the set's models, so the row names what it downloads.
    fn name(self, catalogue: &ModelCatalogue) -> Result<String, CommandError> {
        let names = self
            .ids()
            .iter()
            .map(|id| catalogue.model(*id).map(|model| model.name.as_str()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                CommandError::new("A model of this set is not in this build's catalogue.")
            })?;
        Ok(names.join(" and "))
    }

    fn on_disk(self, models_dir: &Path) -> ModelInstall {
        match self {
            Self::Speech => installed(models_dir),
            Self::Speakers => speaker_models_installed(models_dir),
        }
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelSetInstall {
    NotInstalled,
    Installing {
        downloaded_megabytes: u32,
        total_megabytes: u32,
    },
    Installed,
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct LocalModelSet {
    pub name: String,
    pub size_megabytes: u32,
    pub install: ModelSetInstall,
}

/// The install this app run started, which the disk cannot tell yet or any more.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InstallRun {
    NoneStarted,
    /// From the click until the installer returns.
    Running,
    Failed {
        message: String,
    },
}

/// One install run per model set: the two sets install side by side.
pub struct ModelSetInstallRuns {
    speech: Mutex<InstallRun>,
    speakers: Mutex<InstallRun>,
}

impl Default for ModelSetInstallRuns {
    fn default() -> Self {
        Self {
            speech: Mutex::new(InstallRun::NoneStarted),
            speakers: Mutex::new(InstallRun::NoneStarted),
        }
    }
}

impl ModelSetInstallRuns {
    const fn held(&self, set: ModelSet) -> &Mutex<InstallRun> {
        match set {
            ModelSet::Speech => &self.speech,
            ModelSet::Speakers => &self.speakers,
        }
    }

    fn run(&self, set: ModelSet) -> InstallRun {
        self.held(set)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, set: ModelSet, run: InstallRun) {
        *self
            .held(set)
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = run;
    }
}

/// Rounds to the nearest megabyte, as the docs do, so a set of 36.6 MB reads 37 MB in both.
fn megabytes(bytes: u64) -> u32 {
    u32::try_from(bytes.saturating_add(BYTES_PER_MEGABYTE / 2) / BYTES_PER_MEGABYTE)
        .unwrap_or(u32::MAX)
}

fn shown(on_disk: ModelInstall, run: InstallRun, total_megabytes: u32) -> ModelSetInstall {
    let starting = ModelSetInstall::Installing {
        downloaded_megabytes: 0,
        total_megabytes,
    };
    match (on_disk, run) {
        (ModelInstall::Installed, _) => ModelSetInstall::Installed,
        (
            ModelInstall::Downloading {
                received_bytes,
                total_bytes,
            },
            InstallRun::Running,
        ) => ModelSetInstall::Installing {
            downloaded_megabytes: megabytes(received_bytes),
            total_megabytes: megabytes(total_bytes),
        },
        (ModelInstall::Verifying, InstallRun::Running) => ModelSetInstall::Installing {
            downloaded_megabytes: total_megabytes,
            total_megabytes,
        },
        (
            ModelInstall::NotInstalled | ModelInstall::Failed { .. } | ModelInstall::Cancelled,
            InstallRun::Running,
        ) => starting,
        (_, InstallRun::Failed { message }) => ModelSetInstall::Failed { message },
        (ModelInstall::Failed { .. }, InstallRun::NoneStarted) => ModelSetInstall::Failed {
            message: "The last install failed. Install again.".to_owned(),
        },
        // A download state with no run here is one an earlier app run left; Install resumes it.
        (
            ModelInstall::NotInstalled
            | ModelInstall::Downloading { .. }
            | ModelInstall::Verifying
            | ModelInstall::Cancelled,
            InstallRun::NoneStarted,
        ) => ModelSetInstall::NotInstalled,
    }
}

/// The row of one model set. Reads the catalogue and the models folder; no network.
///
/// # Errors
///
/// A `CommandError` when the pinned catalogue does not parse.
#[tauri::command]
#[specta::specta]
pub async fn local_models(app: AppHandle, set: ModelSet) -> Result<LocalModelSet, CommandError> {
    let catalogue = ModelCatalogue::pinned()
        .map_err(|_| CommandError::new("The model catalogue in this build is invalid."))?;
    let name = set.name(&catalogue)?;
    let size_megabytes = megabytes(
        set.ids()
            .iter()
            .filter_map(|id| catalogue.model(*id))
            .map(|part| part.size)
            .sum(),
    );
    let models_dir = app.state::<DesktopState>().dirs().models();
    let on_disk = tauri::async_runtime::spawn_blocking(move || set.on_disk(&models_dir))
        .await
        .map_err(|_| CommandError::new("The models folder could not be read."))?;
    let run = app.state::<ModelSetInstallRuns>().run(set);
    Ok(LocalModelSet {
        name,
        size_megabytes,
        install: shown(on_disk, run, size_megabytes),
    })
}

/// Starts the install of one model set and returns at once. `local_models` reports its
/// progress.
///
/// # Errors
///
/// A `CommandError` when that set is already installing.
#[tauri::command]
#[specta::specta]
pub async fn install_local_models(app: AppHandle, set: ModelSet) -> Result<(), CommandError> {
    {
        let held = app.state::<ModelSetInstallRuns>();
        let mut run = held
            .held(set)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *run == InstallRun::Running {
            return Err(CommandError::new("These models are already installing."));
        }
        *run = InstallRun::Running;
    }
    let models_dir = app.state::<DesktopState>().dirs().models();
    let installer = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut outcome = InstallRun::NoneStarted;
        for &id in set.ids() {
            // The installer writes each state to its state file, which `local_models` reads.
            if let Err(error) = install(id, &models_dir, Arc::new(|_state| {})).await {
                tracing::error!(exception.message = %error, "the model install failed");
                outcome = InstallRun::Failed {
                    message: error.to_string(),
                };
                break;
            }
        }
        installer.state::<ModelSetInstallRuns>().set(set, outcome);
    });
    Ok(())
}
