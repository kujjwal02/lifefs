//! The two speech engines a job uses. The host builds the proxy client once at start and loads
//! Parakeet when the first job needs it, and again when an install changed the model to load.
//! Each call asks Deepgram in its own language.

use std::path::Path;

use lifefs_device_token::DeviceTokenFile;
use lifefs_stt::{DEEPGRAM_DEFAULT_LANGUAGE, DEEPGRAM_DEFAULT_MODEL, DeepgramProxy};
use lifefs_stt_local::{ModelInstall, Parakeet, installed, parakeet_to_load};

use crate::error::DesktopJobError;

/// Parakeet as the host holds it.
pub(crate) enum LocalModel {
    /// The model files are not complete on disk. The user installs them in Settings.
    NotInstalled,
    Loaded(Parakeet),
}

/// Whether the speech model is complete on disk, so `load_local_model` gives `Loaded`.
#[must_use]
pub(crate) fn is_local_model_installed(models: &Path) -> bool {
    match installed(models) {
        ModelInstall::Installed => true,
        ModelInstall::NotInstalled
        | ModelInstall::Downloading { .. }
        | ModelInstall::Verifying
        | ModelInstall::Failed { .. }
        | ModelInstall::Cancelled => false,
    }
}

/// Whether `local` is not the model `Parakeet::load` would pick from `models` now: none is
/// loaded, or the owner installed the wide model after the host loaded the English one. The
/// host loads again between jobs, so the Settings pane's route is the one the next job takes.
#[must_use]
pub(crate) fn is_local_model_stale(local: &LocalModel, models: &Path) -> bool {
    match local {
        LocalModel::NotInstalled => true,
        LocalModel::Loaded(parakeet) => parakeet_to_load(models)
            .ok()
            .flatten()
            .is_some_and(|picked| picked != parakeet.model()),
    }
}

/// Loads Parakeet from `models` when it is installed. Blocks for seconds. Never downloads.
///
/// # Errors
///
/// Returns `LoadModel` when the installed model does not load.
pub(crate) fn load_local_model(models: &Path) -> Result<LocalModel, DesktopJobError> {
    if !is_local_model_installed(models) {
        return Ok(LocalModel::NotInstalled);
    }
    Parakeet::load(models)
        .map(LocalModel::Loaded)
        .map_err(|error| DesktopJobError::LoadModel {
            detail: error.to_string(),
        })
}

/// The client of the server's Deepgram proxy route. It reads `device_token` before each
/// request, so a device paired again while the host runs sends its new token.
///
/// # Errors
///
/// Returns `ServerUrl`, or `Speech` when the HTTP client cannot be built.
pub(crate) fn deepgram_proxy(
    server: &str,
    device_token: DeviceTokenFile,
) -> Result<DeepgramProxy, DesktopJobError> {
    let server_url = url::Url::parse(server).map_err(|source| DesktopJobError::ServerUrl {
        raw: server.to_owned(),
        source,
    })?;
    Ok(DeepgramProxy::new(
        server_url,
        device_token,
        DEEPGRAM_DEFAULT_MODEL.to_owned(),
        DEEPGRAM_DEFAULT_LANGUAGE.to_owned(),
    )?)
}
