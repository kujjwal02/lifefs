//! The one public entry: pyannote segmentation plus CAM++ voice vectors for one WAV stem.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use lifefs_core::speaker::{SpeakerTurn, VOICE_EMBEDDING_DIMS, VoiceEmbedding};

use crate::engine::Diarizer;
use crate::types::Diarization;
use crate::{DiarizeError, MAX_AUDIO_SAMPLES, SAMPLE_RATE};

const INFERENCE_THREADS: u8 = 4;

/// The name of the embedding model, such as `3dspeaker-campplus-en`. Each `VoiceEmbedding`
/// stores it, so vectors of two models are never compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingModelName(String);

impl EmbeddingModelName {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The two model files `Pyannote::load` reads. The caller names them, so the installer's catalogue
/// is the one place that knows where they are.
#[derive(Debug, Clone)]
pub struct PyannoteModels {
    /// Absolute path of the pyannote segmentation 3.0 ONNX file.
    pub segmentation: PathBuf,
    /// Absolute path of the CAM++ embedding ONNX file.
    pub embedding: PathBuf,
    pub embedding_model: EmbeddingModelName,
}

/// Loaded pyannote diarizer with its embedding extractor.
pub struct Pyannote {
    // The native calls need exclusive access, and one job thread at a time runs inference.
    diarizer: Mutex<Diarizer>,
    embedding_model: EmbeddingModelName,
}

impl Pyannote {
    /// Load both model files. Blocking, no network access.
    ///
    /// # Errors
    /// A model file is missing, cannot be loaded, or does not produce 512 numbers.
    pub fn load(models: PyannoteModels) -> Result<Self, DiarizeError> {
        let diarizer = Diarizer::load(&models.segmentation, &models.embedding, INFERENCE_THREADS)?;
        if usize::try_from(diarizer.dims()) != Ok(VOICE_EMBEDDING_DIMS) {
            return Err(DiarizeError::InvalidOutput);
        }
        Ok(Self {
            diarizer: Mutex::new(diarizer),
            embedding_model: models.embedding_model,
        })
    }

    /// Speaker turns in milliseconds from the start of the stem, and one voice vector for each
    /// speaker with at least 1.5 s of clean speech. A silent stem gives two empty lists.
    ///
    /// # Errors
    /// The stem is not a readable 16 kHz mono 16-bit WAV of at most two hours, or inference fails.
    pub fn separate(
        &self,
        stem: &Path,
    ) -> Result<(Vec<SpeakerTurn>, Vec<VoiceEmbedding>), DiarizeError> {
        let samples = read_stem(stem)?;
        let diarization = self
            .diarizer
            .lock()
            .map_err(|_: PoisonError<_>| DiarizeError::EnginePoisoned)?
            .diarize(&samples)?;
        core_types(diarization, &self.embedding_model)
    }

    /// The embedding model's name, as each `VoiceEmbedding` stores it.
    pub(crate) const fn embedding_model(&self) -> &EmbeddingModelName {
        &self.embedding_model
    }
}

fn read_stem(stem: &Path) -> Result<Vec<f32>, DiarizeError> {
    let mut reader = hound::WavReader::open(stem).map_err(|_| DiarizeError::StemUnreadable)?;
    let spec = reader.spec();
    if spec.channels != 1
        || usize::try_from(spec.sample_rate) != Ok(SAMPLE_RATE)
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err(DiarizeError::StemFormat);
    }
    let sample_count =
        usize::try_from(reader.duration()).map_err(|_| DiarizeError::AudioTooLong)?;
    if sample_count > MAX_AUDIO_SAMPLES {
        return Err(DiarizeError::AudioTooLong);
    }
    reader
        .samples::<i16>()
        .map(|sample| {
            sample
                .map(|value| f32::from(value) / 32_768.0)
                .map_err(|_| DiarizeError::StemUnreadable)
        })
        .collect()
}

fn core_types(
    diarization: Diarization,
    embedding_model: &EmbeddingModelName,
) -> Result<(Vec<SpeakerTurn>, Vec<VoiceEmbedding>), DiarizeError> {
    let narrow_speaker = |index: u32| u8::try_from(index).map_err(|_| DiarizeError::InvalidOutput);
    let narrow_ms = |ms: u64| u32::try_from(ms).map_err(|_| DiarizeError::InvalidOutput);
    let turns = diarization
        .turns
        .iter()
        .map(|turn| {
            Ok(SpeakerTurn {
                speaker: narrow_speaker(turn.speaker)?,
                start_ms: narrow_ms(turn.start_ms)?,
                end_ms: narrow_ms(turn.end_ms)?,
            })
        })
        .collect::<Result<Vec<_>, DiarizeError>>()?;
    let voices = diarization
        .speakers
        .into_iter()
        // A speaker without clean speech has no vector, and an empty one must never be enrolled.
        .filter(|speaker| !speaker.embedding.is_empty())
        .map(|speaker| {
            // A non-finite number would serialise as `null`, and the server refuses that line.
            if speaker.embedding.len() != VOICE_EMBEDDING_DIMS
                || !speaker.embedding.iter().all(|value| value.is_finite())
            {
                return Err(DiarizeError::InvalidOutput);
            }
            Ok(VoiceEmbedding {
                speaker: narrow_speaker(speaker.index)?,
                model: embedding_model.as_str().to_owned(),
                vector: speaker.embedding,
            })
        })
        .collect::<Result<Vec<_>, DiarizeError>>()?;
    Ok((turns, voices))
}
