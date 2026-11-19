//! The two speech engines a job uses. The host builds the proxy client once at start and loads
//! Parakeet when the first job needs it.

use std::path::Path;

use lifefs_stt::{DeepgramProxy, DeviceToken, ProviderKind};
use lifefs_stt_local::{ModelInstall, Parakeet, installed};

use crate::error::DesktopJobError;

/// Parakeet as the host holds it.
pub enum LocalModel {
    /// The model files are not complete on disk. The user installs them in Settings.
    NotInstalled,
    Loaded(Parakeet),
}

/// Whether the speech model is complete on disk, so `load_local_model` gives `Loaded`.
#[must_use]
pub fn is_local_model_installed(models: &Path) -> bool {
    match installed(models) {
        ModelInstall::Installed => true,
        ModelInstall::NotInstalled
        | ModelInstall::Downloading { .. }
        | ModelInstall::Verifying
        | ModelInstall::Failed { .. }
        | ModelInstall::Cancelled => false,
    }
}

/// Loads Parakeet from `models` when it is installed. Blocks for seconds. Never downloads.
///
/// # Errors
///
/// Returns `LoadModel` when the installed model does not load.
pub fn load_local_model(models: &Path) -> Result<LocalModel, DesktopJobError> {
    if !is_local_model_installed(models) {
        return Ok(LocalModel::NotInstalled);
    }
    Parakeet::load(models)
        .map(LocalModel::Loaded)
        .map_err(|error| DesktopJobError::LoadModel {
            detail: error.to_string(),
        })
}

/// The client of the server's Deepgram proxy route, with the token in `device_token_file`.
///
/// # Errors
///
/// Returns `ServerUrl`, `ReadFile` for the token file, or `Speech` when the HTTP client cannot
/// be built.
pub fn deepgram_proxy(
    server: &str,
    device_token_file: &Path,
) -> Result<DeepgramProxy, DesktopJobError> {
    let server_url = url::Url::parse(server).map_err(|source| DesktopJobError::ServerUrl {
        raw: server.to_owned(),
        source,
    })?;
    let token_text =
        std::fs::read_to_string(device_token_file).map_err(|source| DesktopJobError::ReadFile {
            path: device_token_file.to_path_buf(),
            source,
        })?;
    Ok(DeepgramProxy::new(
        server_url,
        DeviceToken::new(&token_text),
        ProviderKind::Deepgram.default_model().to_owned(),
        ProviderKind::Deepgram.default_language().to_owned(),
    )?)
}
