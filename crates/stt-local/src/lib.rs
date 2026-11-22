//! Speech-to-text on this Mac, in process. A pinned model catalogue with the speech and the
//! speaker models, an installer that verifies each model archive before it publishes it,
//! Parakeet with Silero VAD behind `lifefs_stt::SpeechToText`, and Silero VAD alone for the
//! Deepgram route. Nothing here downloads on load.

mod catalogue;
mod detector;
mod download;
mod extract;
mod install_state;
mod parakeet;
mod speech;
mod vad;

pub use crate::catalogue::{Artifact, Model, ModelCatalogue, ModelId, ModelKind, UnknownModelId};
pub use crate::detector::SpeechDetector;
pub use crate::download::{InstallError, InstallProgress, Installer, install, uninstall};
pub use crate::install_state::{
    InstallEvent, InstallFailure, InstallStepError, ModelInstall, installed, installed_files,
    installed_model, speaker_models_installed, step,
};
pub use crate::speech::{Parakeet, SpeechLoadError, parakeet_to_load};

/// The sample rate every model here takes.
pub const SAMPLE_RATE_HZ: usize = 16_000;
/// The longest stretch one inference call takes. It bounds memory per call.
pub(crate) const MAX_CHUNK_SAMPLES: usize = 30 * SAMPLE_RATE_HZ;
/// The longest audio one `transcribe` call takes (six hours).
pub(crate) const MAX_AUDIO_SAMPLES: usize = 6 * 3600 * SAMPLE_RATE_HZ;

/// Why local inference stopped. Never holds transcript text or native diagnostic output.
#[derive(Debug, thiserror::Error)]
pub(crate) enum InferenceError {
    #[error("the audio is not finite 16 kHz mono within six hours")]
    InvalidAudio,
    #[error("the speech model could not be loaded or run")]
    ModelFailed,
}

pub(crate) fn validate_samples(samples: &[f32]) -> Result<(), InferenceError> {
    if samples.len() > MAX_AUDIO_SAMPLES || samples.iter().any(|v| !v.is_finite() || v.abs() > 1.01)
    {
        return Err(InferenceError::InvalidAudio);
    }
    Ok(())
}

pub(crate) fn milliseconds(samples: usize) -> u64 {
    (samples as u64) / 16
}
