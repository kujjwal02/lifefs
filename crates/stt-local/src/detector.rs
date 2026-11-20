//! Silero VAD on its own: where the speech is in a window, with no speech model loaded. The
//! Deepgram route needs only this, so it runs without a Parakeet model installed.

use std::ops::Range;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use lifefs_stt::{SpeechSpan, SttError};

use crate::catalogue::{ModelCatalogue, ModelId};
use crate::download::installed_folder;
use crate::vad::Silero;
use crate::{InferenceError, SpeechLoadError, milliseconds};

/// The provider name a detector failure carries.
const DETECTOR_LABEL: &str = "silero-vad";

/// The warm Silero detector. One window at a time: a second caller waits.
pub struct SpeechDetector {
    vad: Mutex<Silero>,
}

impl SpeechDetector {
    /// Loads Silero VAD from the models directory `dir`. Never downloads.
    ///
    /// # Errors
    ///
    /// Returns `VadNotInstalled`, `UnreadableModels` or `ModelFailed`.
    pub fn load(dir: &Path) -> Result<Self, SpeechLoadError> {
        let catalogue = ModelCatalogue::pinned().map_err(|_| SpeechLoadError::ModelFailed)?;
        Self::load_from(&catalogue, dir)
    }

    /// Loads Silero VAD with a catalogue the caller has already read.
    pub(crate) fn load_from(
        catalogue: &ModelCatalogue,
        dir: &Path,
    ) -> Result<Self, SpeechLoadError> {
        let model = catalogue
            .model(ModelId::SileroVad)
            .ok_or(SpeechLoadError::ModelFailed)?;
        let folder = installed_folder(dir, model)
            .map_err(|_| SpeechLoadError::UnreadableModels)?
            .ok_or(SpeechLoadError::VadNotInstalled)?;
        let vad = Silero::load(&folder.join("silero_vad.onnx"))
            .map_err(|_| SpeechLoadError::ModelFailed)?;
        Ok(Self {
            vad: Mutex::new(vad),
        })
    }

    /// The stretches the detector marks as speech in 16 kHz mono `samples`. Times count from
    /// the first sample.
    ///
    /// # Errors
    ///
    /// Returns `SttError::UnreadableReply` when the detector fails; its class is `Local`.
    pub fn speech_spans(&self, samples: &[i16]) -> Result<Vec<SpeechSpan>, SttError> {
        let regions =
            self.regions(&normalized(samples))
                .map_err(|error| SttError::UnreadableReply {
                    provider: DETECTOR_LABEL.to_owned(),
                    detail: error.to_string(),
                })?;
        Ok(regions.iter().map(span_of).collect())
    }

    /// The sample ranges of speech in normalized `samples`.
    pub(crate) fn regions(&self, samples: &[f32]) -> Result<Vec<Range<usize>>, InferenceError> {
        self.vad()?.regions(samples)
    }

    fn vad(&self) -> Result<MutexGuard<'_, Silero>, InferenceError> {
        // A poisoned lock means an earlier window panicked inside the native model.
        self.vad.lock().map_err(|_| InferenceError::ModelFailed)
    }
}

/// 16-bit samples as the `[-1, 1]` floats the models read.
pub(crate) fn normalized(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect()
}

pub(crate) fn span_of(region: &Range<usize>) -> SpeechSpan {
    SpeechSpan {
        start_ms: milliseconds(region.start),
        end_ms: milliseconds(region.end),
    }
}
