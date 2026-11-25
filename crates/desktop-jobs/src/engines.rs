//! The speech engines a job uses. The host builds the proxy client once at start. It loads the
//! voice detector and Parakeet when the first job needs them, and again when an install changed
//! the model to load. The Deepgram route needs the detector alone, so it runs with no Parakeet
//! model installed. Each call asks Deepgram in its own language.

use std::path::Path;

use lifefs_device_token::DeviceTokenSource;
use lifefs_stt::{DEEPGRAM_DEFAULT_LANGUAGE, DEEPGRAM_DEFAULT_MODEL, DeepgramProxy};
use lifefs_stt_local::{
    ModelId, Parakeet, SpeechDetector, SpeechLoadError, installed_files, parakeet_to_load,
};

use crate::error::DesktopJobError;

/// The local speech models as the host holds them.
pub(crate) enum LocalModel {
    /// The voice detector is not on disk, so no call can be heard. The user installs the speech
    /// set in Settings.
    NotInstalled,
    /// The detector alone: only a language Parakeet v3 does not cover is heard, on Deepgram.
    DetectorOnly(SpeechDetector),
    /// Parakeet holds a detector of its own. The Deepgram route asks this one, so it runs the
    /// same with or without Parakeet.
    Loaded {
        parakeet: Parakeet,
        detector: SpeechDetector,
    },
}

/// Whether the voice detector and a Parakeet model are complete on disk, so
/// `load_local_model` gives `Loaded`.
///
/// # Errors
///
/// Returns `ModelFiles` when the models folder or the catalogue does not read, so a read error
/// never passes as a missing model.
pub(crate) fn is_local_model_installed(models: &Path) -> Result<bool, DesktopJobError> {
    Ok(is_detector_installed(models)?
        && parakeet_to_load(models)
            .map_err(DesktopJobError::ModelFiles)?
            .is_some())
}

/// Whether the voice detector is complete on disk, so a Deepgram route can run.
///
/// # Errors
///
/// Returns `ModelFiles` when the models folder or the catalogue does not read.
pub(crate) fn is_detector_installed(models: &Path) -> Result<bool, DesktopJobError> {
    Ok(installed_files(models, ModelId::SileroVad)
        .map_err(DesktopJobError::ModelFiles)?
        .is_some())
}

/// Whether `local` is not what `load_local_model` would load from `models` now: nothing is
/// loaded, a Parakeet model was installed after the detector alone loaded, or the owner
/// installed the wide model after the host loaded the English one. The host loads again
/// between jobs, so the Settings pane's route is the one the next job takes.
///
/// # Errors
///
/// Returns `ModelFiles` when the models folder or the catalogue does not read.
pub(crate) fn is_local_model_stale(
    local: &LocalModel,
    models: &Path,
) -> Result<bool, DesktopJobError> {
    match local {
        LocalModel::NotInstalled => Ok(true),
        LocalModel::DetectorOnly(_) => is_local_model_installed(models),
        LocalModel::Loaded { parakeet, .. } => Ok(parakeet_to_load(models)
            .map_err(DesktopJobError::ModelFiles)?
            .is_some_and(|picked| picked != parakeet.model())),
    }
}

/// Loads the detector, and Parakeet when the speech set is installed. Blocks for seconds.
/// Never downloads.
///
/// # Errors
///
/// Returns `LoadModel` when an installed model does not load, and `ModelFiles` when the models
/// folder does not read.
pub(crate) fn load_local_model(models: &Path) -> Result<LocalModel, DesktopJobError> {
    // A folder that does not read is not a model that does not load: it fails as
    // `models_unreadable`, as the Settings route says.
    let load_failed = |error: SpeechLoadError| match error {
        SpeechLoadError::UnreadableModels(source) => DesktopJobError::ModelFiles(source),
        SpeechLoadError::ParakeetNotInstalled
        | SpeechLoadError::VadNotInstalled
        | SpeechLoadError::ModelFailed => DesktopJobError::LoadModel {
            detail: error.to_string(),
        },
    };
    let detector = match SpeechDetector::load(models) {
        Ok(detector) => detector,
        Err(SpeechLoadError::VadNotInstalled) => return Ok(LocalModel::NotInstalled),
        Err(error) => return Err(load_failed(error)),
    };
    if !is_local_model_installed(models)? {
        return Ok(LocalModel::DetectorOnly(detector));
    }
    let parakeet = Parakeet::load(models).map_err(load_failed)?;
    Ok(LocalModel::Loaded { parakeet, detector })
}

/// The client of the server's Deepgram proxy route. It reads `device_token` before each
/// request, so a device paired again while the host runs sends its new token.
///
/// # Errors
///
/// Returns `ServerUrl`, or `Speech` when the HTTP client cannot be built.
pub(crate) fn deepgram_proxy(
    server: &str,
    device_token: DeviceTokenSource,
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
