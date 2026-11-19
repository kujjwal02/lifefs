//! The Settings Speech model pane: where the Parakeet speech set stands on disk, and the Install
//! button. The installer writes its state next to the model, so the pane reads progress there.

use std::sync::{Arc, Mutex, PoisonError};

use lifefs_stt_local::{ModelCatalogue, ModelId, ModelInstall, install, installed};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;

const BYTES_PER_MEGABYTE: u64 = 1_000_000;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpeechModelInstall {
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
pub struct SpeechModel {
    pub name: String,
    pub size_megabytes: u32,
    pub install: SpeechModelInstall,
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

pub struct SpeechInstall {
    run: Mutex<InstallRun>,
}

impl Default for SpeechInstall {
    fn default() -> Self {
        Self {
            run: Mutex::new(InstallRun::NoneStarted),
        }
    }
}

impl SpeechInstall {
    fn run(&self) -> InstallRun {
        self.run
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, run: InstallRun) {
        *self.run.lock().unwrap_or_else(PoisonError::into_inner) = run;
    }
}

fn megabytes(bytes: u64) -> u32 {
    u32::try_from(bytes / BYTES_PER_MEGABYTE).unwrap_or(u32::MAX)
}

fn shown(on_disk: ModelInstall, run: InstallRun, total_megabytes: u32) -> SpeechModelInstall {
    let starting = SpeechModelInstall::Installing {
        downloaded_megabytes: 0,
        total_megabytes,
    };
    match (on_disk, run) {
        (ModelInstall::Installed, _) => SpeechModelInstall::Installed,
        (
            ModelInstall::Downloading {
                received_bytes,
                total_bytes,
            },
            InstallRun::Running,
        ) => SpeechModelInstall::Installing {
            downloaded_megabytes: megabytes(received_bytes),
            total_megabytes: megabytes(total_bytes),
        },
        (ModelInstall::Verifying, InstallRun::Running) => SpeechModelInstall::Installing {
            downloaded_megabytes: total_megabytes,
            total_megabytes,
        },
        (
            ModelInstall::NotInstalled | ModelInstall::Failed { .. } | ModelInstall::Cancelled,
            InstallRun::Running,
        ) => starting,
        (_, InstallRun::Failed { message }) => SpeechModelInstall::Failed { message },
        (ModelInstall::Failed { .. }, InstallRun::NoneStarted) => SpeechModelInstall::Failed {
            message: "The last install failed. Install again.".to_owned(),
        },
        // A download state with no run here is one an earlier app run left; Install resumes it.
        (
            ModelInstall::NotInstalled
            | ModelInstall::Downloading { .. }
            | ModelInstall::Verifying
            | ModelInstall::Cancelled,
            InstallRun::NoneStarted,
        ) => SpeechModelInstall::NotInstalled,
    }
}

/// The speech model row. Reads the catalogue and the models folder; no network.
///
/// # Errors
///
/// A `CommandError` when the pinned catalogue does not parse.
#[tauri::command]
#[specta::specta]
pub async fn speech_model(app: AppHandle) -> Result<SpeechModel, CommandError> {
    let catalogue = ModelCatalogue::pinned()
        .map_err(|_| CommandError::new("The speech model catalogue in this build is invalid."))?;
    let model = catalogue
        .model(ModelId::ParakeetTdtV3)
        .ok_or_else(|| CommandError::new("The speech model is not in this build's catalogue."))?;
    let name = model.name.clone();
    let size_megabytes = megabytes(
        ModelId::SPEECH_SET
            .iter()
            .filter_map(|id| catalogue.model(*id))
            .map(|part| part.size)
            .sum(),
    );
    let models_dir = app.state::<DesktopState>().dirs().speech_models();
    let on_disk = tauri::async_runtime::spawn_blocking(move || installed(&models_dir))
        .await
        .map_err(|_| CommandError::new("The models folder could not be read."))?;
    let run = app.state::<SpeechInstall>().run();
    Ok(SpeechModel {
        name,
        size_megabytes,
        install: shown(on_disk, run, size_megabytes),
    })
}

/// Starts the install and returns at once. `speech_model` reports its progress.
///
/// # Errors
///
/// A `CommandError` when an install is already running.
#[tauri::command]
#[specta::specta]
pub async fn install_speech_model(app: AppHandle) -> Result<(), CommandError> {
    {
        let held = app.state::<SpeechInstall>();
        let mut run = held.run.lock().unwrap_or_else(PoisonError::into_inner);
        if *run == InstallRun::Running {
            return Err(CommandError::new("The speech model is already installing."));
        }
        *run = InstallRun::Running;
    }
    let models_dir = app.state::<DesktopState>().dirs().speech_models();
    let installer = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut outcome = InstallRun::NoneStarted;
        for id in ModelId::SPEECH_SET {
            // The installer writes each state to its state file, which `speech_model` reads.
            if let Err(error) = install(id, &models_dir, Arc::new(|_state| {})).await {
                tracing::error!(exception.message = %error, "the speech model install failed");
                outcome = InstallRun::Failed {
                    message: error.to_string(),
                };
                break;
            }
        }
        installer.state::<SpeechInstall>().set(outcome);
    });
    Ok(())
}
