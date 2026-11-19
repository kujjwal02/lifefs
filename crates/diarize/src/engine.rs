//! The native diarizer and embedding extractor, with every native result checked before use.

use std::{collections::BTreeMap, path::Path};

use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerDiarizationSegment, OfflineSpeakerSegmentationModelConfig,
    OfflineSpeakerSegmentationPyannoteModelConfig, SpeakerEmbeddingExtractor,
};

use crate::bounds::{
    embedding_config, milliseconds, model_path, normalize, sample_ms, sample_offset,
    validate_audio,
};
use crate::types::{Diarization, DiarizedSpeaker, Turn};
use crate::{
    CLUSTER_THRESHOLD, DiarizeError, MAX_AUDIO_SAMPLES, MAX_EMBEDDING_SAMPLES, MAX_SPEAKERS,
    MAX_TURNS, MIN_EMBEDDING_SAMPLES,
};

/// Loaded embedding extractor. Not `Clone`: one owner serializes each native object.
pub(crate) struct Embedder {
    extractor: SpeakerEmbeddingExtractor,
}

impl Embedder {
    /// `threads` must be 1..=8. No network access.
    pub(crate) fn load(model: &Path, threads: u8) -> Result<Self, DiarizeError> {
        if !(1..=8).contains(&threads) {
            return Err(DiarizeError::InvalidOptions);
        }
        let extractor = SpeakerEmbeddingExtractor::create(&embedding_config(model, threads)?)
            .ok_or(DiarizeError::ModelLoad)?;
        if !(1..=4096).contains(&extractor.dim()) {
            return Err(DiarizeError::InvalidOutput);
        }
        Ok(Self { extractor })
    }

    /// Vector length the loaded model produces.
    pub(crate) fn dims(&self) -> i32 {
        self.extractor.dim()
    }

    /// Embed a clean single-speaker clip of 1.5 to 8 s. A longer clip is rejected.
    fn embed(&mut self, samples: &[f32]) -> Result<Vec<f32>, DiarizeError> {
        validate_audio(samples, MAX_EMBEDDING_SAMPLES)?;
        if samples.len() < MIN_EMBEDDING_SAMPLES {
            return Err(DiarizeError::InsufficientSpeech);
        }
        if !samples.iter().any(|sample| sample.abs() > 0.000_01) {
            return Err(DiarizeError::InsufficientSpeech);
        }
        let stream = self
            .extractor
            .create_stream()
            .ok_or(DiarizeError::Inference)?;
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        if !self.extractor.is_ready(&stream) {
            return Err(DiarizeError::InsufficientSpeech);
        }
        let mut embedding = self
            .extractor
            .compute(&stream)
            .ok_or(DiarizeError::Inference)?;
        normalize(&mut embedding)?;
        Ok(embedding)
    }
}

/// Loaded offline diarizer plus a separate extractor for the per-speaker centroids.
///
/// sherpa-onnx 2.0.1's safe Rust API has only the whole-file `process` call, so one run cannot
/// be interrupted. To stop it, the caller ends the process that owns this object.
pub(crate) struct Diarizer {
    native: OfflineSpeakerDiarization,
    embedder: Embedder,
}

impl Diarizer {
    /// Load pyannote segmentation 3.0 and CAM++ from absolute paths. Blocking.
    pub(crate) fn load(
        segmentation: &Path,
        embedding: &Path,
        threads: u8,
    ) -> Result<Self, DiarizeError> {
        if !(1..=8).contains(&threads) {
            return Err(DiarizeError::InvalidOptions);
        }
        let config = OfflineSpeakerDiarizationConfig {
            segmentation: OfflineSpeakerSegmentationModelConfig {
                pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                    model: Some(model_path(segmentation)?),
                    window_shift_ratio: 0.1,
                },
                num_threads: i32::from(threads),
                ..Default::default()
            },
            embedding: embedding_config(embedding, threads)?,
            clustering: FastClusteringConfig {
                threshold: CLUSTER_THRESHOLD,
                ..Default::default()
            },
            min_duration_on: 0.2,
            min_duration_off: 0.5,
        };
        let native = OfflineSpeakerDiarization::create(&config).ok_or(DiarizeError::ModelLoad)?;
        if native.sample_rate() != 16_000 {
            return Err(DiarizeError::InvalidOutput);
        }
        Ok(Self {
            native,
            embedder: Embedder::load(embedding, threads)?,
        })
    }

    /// Vector length of the centroids this diarizer returns.
    pub(crate) fn dims(&self) -> i32 {
        self.embedder.dims()
    }

    /// Diarize a finite 16 kHz mono waveform, then compute unit-norm speaker centroids.
    /// A speaker without 1.5 s of clean speech keeps its turns and has an empty embedding.
    /// Empty or silent input succeeds with no speakers.
    pub(crate) fn diarize(&mut self, samples: &[f32]) -> Result<Diarization, DiarizeError> {
        validate_audio(samples, MAX_AUDIO_SAMPLES)?;
        if samples.len() < MIN_EMBEDDING_SAMPLES
            || !samples.iter().any(|sample| sample.abs() > 0.000_01)
        {
            return Ok(Diarization::default());
        }
        let result = self
            .native
            .process(samples)
            .ok_or(DiarizeError::Inference)?;
        if !(0..=i32::try_from(MAX_TURNS).map_err(|_| DiarizeError::InvalidOutput)?)
            .contains(&result.num_segments())
            || !(0..=64).contains(&result.num_speakers())
        {
            return Err(DiarizeError::InvalidOutput);
        }
        let turns = canonical_turns(result.sort_by_start_time(), samples.len())?;
        let speakers = voices(&mut self.embedder, samples, &turns)?;
        Ok(Diarization { turns, speakers })
    }
}

/// Speaker indices follow first appearance, so they do not depend on the native cluster numbers.
fn canonical_turns(
    segments: Vec<OfflineSpeakerDiarizationSegment>,
    sample_count: usize,
) -> Result<Vec<Turn>, DiarizeError> {
    let mut indices = BTreeMap::new();
    let mut turns = Vec::with_capacity(segments.len());
    for segment in segments {
        let start_ms = milliseconds(segment.start, sample_count)?;
        let end_ms = milliseconds(segment.end, sample_count)?;
        if segment.speaker < 0 || start_ms >= end_ms {
            return Err(DiarizeError::InvalidOutput);
        }
        let next = u32::try_from(indices.len()).map_err(|_| DiarizeError::InvalidOutput)?;
        let speaker = *indices.entry(segment.speaker).or_insert(next);
        if indices.len() > MAX_SPEAKERS {
            return Err(DiarizeError::InvalidOutput);
        }
        turns.push(Turn {
            start_ms,
            end_ms,
            speaker,
        });
    }
    turns.sort_by_key(|turn| (turn.start_ms, turn.end_ms, turn.speaker));
    Ok(turns)
}

/// For each speaker index up to the highest in `turns`: the duration-weighted mean embedding of
/// its three longest clean turns, at most 8 s each. Turns are checked against the audio, so a
/// bad turn cannot index outside it.
fn voices(
    embedder: &mut Embedder,
    samples: &[f32],
    turns: &[Turn],
) -> Result<Vec<DiarizedSpeaker>, DiarizeError> {
    let duration = sample_ms(samples.len());
    if turns.len() > MAX_TURNS
        || turns.iter().any(|turn| {
            turn.start_ms >= turn.end_ms
                || turn.end_ms > duration + 50
                || turn.speaker as usize >= MAX_SPEAKERS
        })
    {
        return Err(DiarizeError::InvalidOptions);
    }
    let total = turns.iter().map(|turn| turn.speaker + 1).max().unwrap_or(0);
    let mut speakers = Vec::with_capacity(total as usize);
    for index in 0..total {
        let embedding = centroid(embedder, index, turns, samples)?;
        speakers.push(DiarizedSpeaker { index, embedding });
    }
    Ok(speakers)
}

fn centroid(
    embedder: &mut Embedder,
    index: u32,
    turns: &[Turn],
    samples: &[f32],
) -> Result<Vec<f32>, DiarizeError> {
    let mut clean = clean_turns(index, turns);
    clean.sort_by_key(|turn| {
        (
            std::cmp::Reverse(turn.end_ms - turn.start_ms),
            turn.start_ms,
        )
    });
    let mut weight = 0_f64;
    let mut accumulated = Vec::<f64>::new();
    for turn in clean.iter().take(3) {
        let end = sample_offset(turn.end_ms)?.min(samples.len());
        let start = sample_offset(turn.start_ms)?.max(end.saturating_sub(MAX_EMBEDDING_SAMPLES));
        let clip = samples
            .get(start..end)
            .ok_or(DiarizeError::InvalidOutput)?;
        if clip.len() < MIN_EMBEDDING_SAMPLES {
            continue;
        }
        let embedding = match embedder.embed(clip) {
            Err(DiarizeError::InsufficientSpeech) => continue,
            embedded => embedded?,
        };
        if accumulated.is_empty() {
            accumulated.resize(embedding.len(), 0.0);
        }
        if accumulated.len() != embedding.len() {
            return Err(DiarizeError::InvalidOutput);
        }
        #[allow(clippy::cast_precision_loss)] // <=128000 samples, exactly represented
        let duration = clip.len() as f64;
        for (sum, value) in accumulated.iter_mut().zip(embedding) {
            *sum += f64::from(value) * duration;
        }
        weight += duration;
    }
    if weight == 0. {
        return Ok(Vec::new());
    }
    #[allow(clippy::cast_possible_truncation)] // average of normalized components
    let mut centroid: Vec<_> = accumulated
        .iter()
        .map(|value| (value / weight) as f32)
        .collect();
    normalize(&mut centroid)?;
    Ok(centroid)
}

// Prefix maxima and a binary search avoid a quadratic overlap scan on long meetings.
fn clean_turns(index: u32, turns: &[Turn]) -> Vec<Turn> {
    let mut others: Vec<_> = turns.iter().filter(|turn| turn.speaker != index).collect();
    others.sort_by_key(|turn| turn.start_ms);
    let mut until = 0;
    let maximum_ends: Vec<_> = others
        .iter()
        .map(|turn| {
            until = until.max(turn.end_ms);
            until
        })
        .collect();
    turns
        .iter()
        .filter(|turn| {
            if turn.speaker != index || turn.end_ms - turn.start_ms < 1500 {
                return false;
            }
            let earlier = others.partition_point(|other| other.start_ms < turn.end_ms);
            earlier
                .checked_sub(1)
                .and_then(|last| maximum_ends.get(last))
                .is_none_or(|latest_end| *latest_end <= turn.start_ms)
        })
        .copied()
        .collect()
}
