//! Parakeet with Silero VAD as one `SpeechToText` provider. The audio stays in this process: the
//! "upload" is 16-bit PCM handed to the model.

use crate::{
    InferenceError, SAMPLE_RATE_HZ,
    catalogue::{ModelCatalogue, ModelId},
    download::installed_folder,
    milliseconds,
    parakeet::{SpeechSegment, TdtRecognizer},
    vad::Silero,
};
use lifefs_stt::{
    EncodedAudio, LocalReply, SpeechSpan, SpeechToText, SttError, SttProvider, Utterance, Word,
};
use sha2::{Digest, Sha256};
use std::{fmt::Write as _, path::Path, sync::Mutex};

/// The Silero settings in `vad.rs` and the reply's `speech_spans` field, named in the reply
/// cache key: a reply made with other boundaries or without the field is not reused.
const VAD_KEY: &str = "silero-t0.5-s0.5-m0.15-speech-spans";

/// Why the local speech models could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum SpeechLoadError {
    #[error("no Parakeet model is installed in the models directory; install parakeet-tdt-0.6b-v3")]
    ParakeetNotInstalled,
    #[error("the Silero VAD model is not installed in the models directory; install silero-vad")]
    VadNotInstalled,
    #[error("the models directory holds an unsafe path or cannot be read")]
    UnreadableModels,
    #[error("the installed speech model could not be loaded")]
    ModelFailed,
}

/// The Parakeet model `Parakeet::load` loads from the models directory `dir`: the
/// wide-coverage one when both are installed. `None` when neither is.
///
/// # Errors
///
/// Returns `ModelFailed` when the pinned catalogue does not read, or `UnreadableModels`.
pub fn parakeet_to_load(dir: &Path) -> Result<Option<ModelId>, SpeechLoadError> {
    let catalogue = ModelCatalogue::pinned().map_err(|_| SpeechLoadError::ModelFailed)?;
    for id in [ModelId::ParakeetTdtV3, ModelId::ParakeetTdt110mEn] {
        let model = catalogue.model(id).ok_or(SpeechLoadError::ModelFailed)?;
        if installed_folder(dir, model)
            .map_err(|_| SpeechLoadError::UnreadableModels)?
            .is_some()
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Warm Parakeet and Silero VAD. One window at a time: a second caller waits.
pub struct Parakeet {
    model: ModelId,
    /// ISO 639-1 codes of the languages the loaded model covers, from the catalogue.
    languages: Vec<String>,
    engines: Mutex<Engines>,
}

struct Engines {
    recognizer: TdtRecognizer,
    vad: Silero,
}

impl Parakeet {
    /// Loads the installed Parakeet model (the wide-coverage one when both are installed) and
    /// the VAD from the models directory `dir`. Never downloads.
    ///
    /// # Errors
    ///
    /// Returns `SpeechLoadError` naming the missing model or the load failure.
    pub fn load(dir: &Path) -> Result<Self, SpeechLoadError> {
        let catalogue = ModelCatalogue::pinned().map_err(|_| SpeechLoadError::ModelFailed)?;
        let folder_of = |id: ModelId| {
            let model = catalogue.model(id).ok_or(SpeechLoadError::ModelFailed)?;
            installed_folder(dir, model).map_err(|_| SpeechLoadError::UnreadableModels)
        };
        let vad_folder = folder_of(ModelId::SileroVad)?.ok_or(SpeechLoadError::VadNotInstalled)?;
        let model = parakeet_to_load(dir)?.ok_or(SpeechLoadError::ParakeetNotInstalled)?;
        let parakeet_folder = folder_of(model)?.ok_or(SpeechLoadError::ParakeetNotInstalled)?;
        let languages = catalogue
            .model(model)
            .map(|entry| entry.languages.clone())
            .ok_or(SpeechLoadError::ModelFailed)?;
        let recognizer =
            TdtRecognizer::load(&parakeet_folder).map_err(|_| SpeechLoadError::ModelFailed)?;
        let vad = Silero::load(&vad_folder.join("silero_vad.onnx"))
            .map_err(|_| SpeechLoadError::ModelFailed)?;
        Ok(Self {
            model,
            languages,
            engines: Mutex::new(Engines { recognizer, vad }),
        })
    }

    /// The Parakeet model that was loaded.
    #[must_use]
    pub fn model(&self) -> ModelId {
        self.model
    }

    /// Whether the loaded model covers `language`, an ISO 639-1 code such as `de`. Parakeet v3
    /// covers 25 European languages; the 110M model covers English only.
    #[must_use]
    pub fn covers(&self, language: &str) -> bool {
        self.languages.iter().any(|covered| covered == language)
    }

    /// The stretches the voice activity detector marks as speech in 16 kHz mono `samples`,
    /// with no speech model run. Times count from the first sample.
    ///
    /// # Errors
    ///
    /// Returns `SttError::UnreadableReply` when the detector fails; its class is `Local`.
    pub fn speech_spans(&self, samples: &[i16]) -> Result<Vec<SpeechSpan>, SttError> {
        let normalized = normalized(samples);
        let mut engines = self.engines().map_err(|error| self.failed(&error))?;
        let regions = engines
            .vad
            .regions(&normalized)
            .map_err(|error| self.failed(&error))?;
        Ok(regions.iter().map(span_of).collect())
    }

    /// Transcribes one stretch of 16 kHz mono samples. Times count from its first sample.
    /// `speech_spans` is empty when the VAD found no speech; the utterances are empty when the VAD or
    /// the model found none.
    ///
    /// # Errors
    ///
    /// Returns `SttError::UnreadableReply` when the model fails; its class is `Local`.
    pub fn heard(&self, samples: &[i16]) -> Result<LocalReply, SttError> {
        let (segments, speech_spans) = self
            .segments(&normalized(samples))
            .map_err(|error| self.failed(&error))?;
        Ok(LocalReply {
            speech_spans,
            utterances: segments.into_iter().map(utterance_of).collect(),
        })
    }

    /// The segments the model heard, and the stretches the VAD marked as speech.
    fn segments(
        &self,
        samples: &[f32],
    ) -> Result<(Vec<SpeechSegment>, Vec<SpeechSpan>), InferenceError> {
        let mut engines = self.engines()?;
        let regions = engines.vad.regions(samples)?;
        let mut segments = Vec::new();
        let speech_spans = regions.iter().map(span_of).collect();
        for region in regions {
            let offset_ms = milliseconds(region.start);
            let speech = samples.get(region).ok_or(InferenceError::ModelFailed)?;
            for mut segment in engines.recognizer.transcribe(speech)? {
                segment.shift(offset_ms);
                segments.push(segment);
            }
        }
        Ok((segments, speech_spans))
    }

    fn engines(&self) -> Result<std::sync::MutexGuard<'_, Engines>, InferenceError> {
        // A poisoned lock means an earlier window panicked inside the native model.
        self.engines.lock().map_err(|_| InferenceError::ModelFailed)
    }

    fn failed(&self, error: &InferenceError) -> SttError {
        SttError::UnreadableReply {
            provider: self.label(),
            detail: error.to_string(),
        }
    }
}

fn normalized(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect()
}

fn span_of(region: &std::ops::Range<usize>) -> SpeechSpan {
    SpeechSpan {
        start_ms: milliseconds(region.start),
        end_ms: milliseconds(region.end),
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "a millisecond offset within six hours is exact in an f64"
)]
fn seconds(ms: u64) -> f64 {
    ms as f64 / 1000.0
}

fn utterance_of(segment: SpeechSegment) -> Utterance {
    Utterance {
        start_s: seconds(segment.start_ms),
        end_s: seconds(segment.end_ms),
        // Parakeet does not separate speakers.
        speaker: None,
        text: segment.text,
        words: segment
            .words
            .unwrap_or_default()
            .into_iter()
            .map(|word| Word {
                start_s: seconds(word.start_ms),
                end_s: seconds(word.end_ms),
                text: word.text,
            })
            .collect(),
    }
}

impl SpeechToText for Parakeet {
    fn kind(&self) -> SttProvider {
        SttProvider::Parakeet
    }

    fn label(&self) -> String {
        format!("parakeet/{}", self.model.as_str())
    }

    /// 16-bit little-endian PCM: the model reads samples, so nothing is compressed.
    fn encode(&self, samples: &[i16]) -> Result<EncodedAudio, SttError> {
        let bytes: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let mut sha256 = String::with_capacity(64);
        for byte in Sha256::digest(&bytes) {
            write!(sha256, "{byte:02x}").map_err(|error| SttError::Encode {
                detail: error.to_string(),
            })?;
        }
        Ok(EncodedAudio { bytes, sha256 })
    }

    fn request_key(&self) -> String {
        format!(
            "parakeet/{}/{VAD_KEY}/pcm-s16le-{SAMPLE_RATE_HZ}",
            self.model.as_str()
        )
    }

    /// Takes the audio `encode` made and returns a `LocalReply` as JSON, which
    /// `lifefs_stt::read_utterances` reads back.
    fn transcribe(&self, audio: &EncodedAudio) -> Result<serde_json::Value, SttError> {
        let (pairs, odd_byte) = audio.bytes.as_chunks::<2>();
        if !odd_byte.is_empty() {
            return Err(SttError::Encode {
                detail: "the PCM audio holds half a sample".to_owned(),
            });
        }
        let samples: Vec<i16> = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
        Ok(self.heard(&samples)?.into_json())
    }
}
