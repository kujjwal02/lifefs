//! The one public entry: pyannote segmentation plus CAM++ voice vectors for one WAV stem.

use std::{
    path::Path,
    sync::{Mutex, PoisonError},
};

use lifefs_core::speaker::{SpeakerTurn, VOICE_EMBEDDING_DIMS, VoiceEmbedding};

use crate::engine::Diarizer;
use crate::types::Diarization;
use crate::{DiarizeError, MAX_AUDIO_SAMPLES, SAMPLE_RATE};

/// Folder and file of the segmentation model below the models folder. The pinned catalogue of
/// `lifefs-stt-local` installs it, and its entry names the same folder and file.
const SEGMENTATION_MODEL: (&str, &str) = ("pyannote-segmentation-3-0", "model.onnx");
/// The embedding model's folder is also the name stored with each vector, so vectors of two
/// models are never compared.
const EMBEDDING_MODEL: &str = "3dspeaker-campplus-en";
const EMBEDDING_MODEL_FILE: &str = "3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx";
const INFERENCE_THREADS: u8 = 4;

/// Whether both model files are in the models folder `models`, so `Pyannote::load` finds them.
/// Loads nothing.
#[must_use]
pub fn models_installed(models: &Path) -> bool {
    let (segmentation_folder, segmentation_file) = SEGMENTATION_MODEL;
    models
        .join(segmentation_folder)
        .join(segmentation_file)
        .is_file()
        && models
            .join(EMBEDDING_MODEL)
            .join(EMBEDDING_MODEL_FILE)
            .is_file()
}

/// The embedding model's name, as each `VoiceEmbedding` stores it.
pub(crate) const fn embedding_model() -> &'static str {
    EMBEDDING_MODEL
}

/// Loaded pyannote diarizer with its embedding extractor.
pub struct Pyannote {
    // The native calls need exclusive access, and one job thread at a time runs inference.
    diarizer: Mutex<Diarizer>,
}

impl Pyannote {
    /// Load both models from the absolute local models folder. Blocking, no network access.
    ///
    /// # Errors
    /// A model file is missing, cannot be loaded, or does not produce 512 numbers.
    pub fn load(models: &Path) -> Result<Self, DiarizeError> {
        let (segmentation_folder, segmentation_file) = SEGMENTATION_MODEL;
        let diarizer = Diarizer::load(
            &models.join(segmentation_folder).join(segmentation_file),
            &models.join(EMBEDDING_MODEL).join(EMBEDDING_MODEL_FILE),
            INFERENCE_THREADS,
        )?;
        if usize::try_from(diarizer.dims()) != Ok(VOICE_EMBEDDING_DIMS) {
            return Err(DiarizeError::InvalidOutput);
        }
        Ok(Self {
            diarizer: Mutex::new(diarizer),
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
        core_types(diarization)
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
                model: EMBEDDING_MODEL.to_owned(),
                vector: speaker.embedding,
            })
        })
        .collect::<Result<Vec<_>, DiarizeError>>()?;
    Ok((turns, voices))
}
