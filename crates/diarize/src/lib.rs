//! Local offline diarization and CAM++ embeddings via the official sherpa-onnx bindings.
//!
//! Synchronous and blocking: call on a worker's dedicated inference thread, never a Tokio reactor.
//! No downloads, persistence, subprocesses, transcript text, or person identification live here.

mod pyannote;
mod types;
pub use pyannote::Pyannote;
pub use types::DiarizeError;
use types::{Clustering, Diarization, DiarizedSpeaker, Options, Progress, Stage, Turn};

use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
    SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Required input sample rate (mono, finite f32 in [-1, 1]).
pub const SAMPLE_RATE: usize = 16_000;
/// Bound the in-memory waveform to two hours; worker/engine may choose a stricter limit.
pub const MAX_AUDIO_SAMPLES: usize = SAMPLE_RATE * 60 * 60 * 2;
/// Clean speech required for a useful identity embedding.
pub const MIN_EMBEDDING_SAMPLES: usize = SAMPLE_RATE * 3 / 2;
/// Cap each centroid observation to eight seconds and use at most three longest turns.
pub const MAX_EMBEDDING_SAMPLES: usize = SAMPLE_RATE * 8;
/// Cosine-distance clustering cutoff: higher merges more. See README calibration.
pub const DEFAULT_CLUSTER_THRESHOLD: f32 = 0.60;
const MAX_TURNS: usize = 100_000;
const MAX_SPEAKERS: usize = 64;

/// Loaded embedding extractor. Not Clone: one owner serializes each native object.
pub struct Embedder {
    extractor: SpeakerEmbeddingExtractor,
}

impl Embedder {
    /// Load a caller-verified local model; no network access. `threads` must be 1..=8.
    pub fn load(model: &Path, threads: u8) -> Result<Self, DiarizeError> {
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

    /// Embed a clean single-speaker clip (1.5..=8 s); longer clips are explicitly rejected.
    /// Cancellation is checked before and after native inference; see Diarizer's cancellation note.
    pub fn embed(&mut self, samples: &[f32], cancelled: &AtomicBool) -> Result<Vec<f32>, DiarizeError> {
        check_cancel(cancelled)?;
        validate_audio(samples, MAX_EMBEDDING_SAMPLES)?;
        if samples.len() < MIN_EMBEDDING_SAMPLES {
            return Err(DiarizeError::InsufficientSpeech);
        }
        if !samples.iter().any(|sample| sample.abs() > 0.000_01) {
            return Err(DiarizeError::InsufficientSpeech);
        }
        let stream = self.extractor.create_stream().ok_or(DiarizeError::Inference)?;
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        if !self.extractor.is_ready(&stream) {
            return Err(DiarizeError::InsufficientSpeech);
        }
        let mut embedding = self.extractor.compute(&stream).ok_or(DiarizeError::Inference)?;
        check_cancel(cancelled)?;
        normalize(&mut embedding)?;
        Ok(embedding)
    }
}

/// Loaded offline diarizer plus a separate extractor for per-cluster centroids.
///
/// sherpa-onnx 2.0.1's safe Rust API exposes only whole-file `process`, NOT its C callback API.
/// Cooperative cancellation is observed around that call and each <=8 s centroid extraction;
/// it never returns partial success. For immediate cancellation during segmentation/clustering,
/// the engine MUST kill its owned transcriber process (architecture §5). Dropping a Rust future
/// cannot interrupt native inference. Progress reports honest stage boundaries, not invented %.
pub struct Diarizer {
    native: OfflineSpeakerDiarization,
    config: OfflineSpeakerDiarizationConfig,
    embedder: Embedder,
}

impl Diarizer {
    /// Load pyannote segmentation 3.0 and CAM++ from absolute caller-verified model paths.
    /// Loading and inference are blocking. No arbitrary path joins or model downloads occur here.
    pub fn load(segmentation: &Path, embedding: &Path, threads: u8) -> Result<Self, DiarizeError> {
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
                threshold: DEFAULT_CLUSTER_THRESHOLD,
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
            config,
            embedder: Embedder::load(embedding, threads)?,
        })
    }

    /// Diarize a finite 16 kHz mono waveform, then compute normalized speaker centroids.
    /// Indices are canonicalized by first appearance, independent of the native cluster numbering.
    /// Tiny clusters without 1.5 s of clean speech keep turns but have an empty embedding;
    /// the engine must not enroll or identify these. Empty/silent input succeeds with no speakers.
    pub fn diarize(
        &mut self,
        samples: &[f32],
        options: Options,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(Progress),
    ) -> Result<Diarization, DiarizeError> {
        check_cancel(cancelled)?;
        validate_audio(samples, MAX_AUDIO_SAMPLES)?;
        self.config.clustering = options.clustering.config()?;
        if samples.len() < MIN_EMBEDDING_SAMPLES
            || !samples.iter().any(|sample| sample.abs() > 0.000_01)
        {
            progress(Progress {
                stage: Stage::Complete,
                completed: 0,
                total: 0,
            });
            check_cancel(cancelled)?;
            return Ok(Diarization::default());
        }
        self.native.set_config(&self.config);
        progress(Progress {
            stage: Stage::Clustering,
            completed: 0,
            total: 1,
        });
        check_cancel(cancelled)?;
        let result = self.native.process(samples).ok_or(DiarizeError::Inference)?;
        check_cancel(cancelled)?;
        if !(0..=i32::try_from(MAX_TURNS).map_err(|_| DiarizeError::InvalidOutput)?)
            .contains(&result.num_segments())
            || !(0..=64).contains(&result.num_speakers())
        {
            return Err(DiarizeError::InvalidOutput);
        }
        let raw = result.sort_by_start_time();
        let mut indices = BTreeMap::new();
        let mut turns = Vec::with_capacity(raw.len());
        for segment in raw {
            let start_ms = milliseconds(segment.start, samples.len())?;
            let end_ms = milliseconds(segment.end, samples.len())?;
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
        let speakers = voices(&mut self.embedder, samples, &turns, cancelled, progress)?;
        Ok(Diarization { turns, speakers })
    }
}

/// Voice centroids for speaker turns from any source (this diarizer, another model, or a hosted
/// provider): for each speaker index up to the highest in `turns`, the duration-weighted mean
/// embedding of its three longest clean turns (at most 8 s each), and its union speech. A speaker
/// without 1.5 s of clean speech keeps an empty embedding (never enroll or identify it).
/// Turns are validated against the audio, so untrusted turns cannot index outside it.
pub fn voices(
    embedder: &mut Embedder,
    samples: &[f32],
    turns: &[Turn],
    cancelled: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Vec<DiarizedSpeaker>, DiarizeError> {
    check_cancel(cancelled)?;
    validate_audio(samples, MAX_AUDIO_SAMPLES)?;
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
        check_cancel(cancelled)?;
        progress(Progress {
            stage: Stage::Embeddings,
            completed: index,
            total,
        });
        check_cancel(cancelled)?;
        let own: Vec<_> = turns
            .iter()
            .filter(|turn| turn.speaker == index)
            .copied()
            .collect();
        let speech_ms = union_speech(&own);
        let embedding = centroid(embedder, index, turns, samples, cancelled)?;
        speakers.push(DiarizedSpeaker {
            index,
            embedding,
            speech_ms,
        });
    }
    check_cancel(cancelled)?;
    progress(Progress {
        stage: Stage::Complete,
        completed: total,
        total,
    });
    check_cancel(cancelled)?;
    Ok(speakers)
}

fn centroid(
    embedder: &mut Embedder,
    index: u32,
    turns: &[Turn],
    samples: &[f32],
    cancelled: &AtomicBool,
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
        let clip = samples.get(start..end).ok_or(DiarizeError::InvalidOutput)?;
        if clip.len() < MIN_EMBEDDING_SAMPLES {
            continue;
        }
        let embedding = match embedder.embed(clip, cancelled) {
            Err(DiarizeError::InsufficientSpeech) => continue,
            result => result?,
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

// Prefix maxima + binary search avoid a quadratic overlap scan on long meetings.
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
            let count = others.partition_point(|other| other.start_ms < turn.end_ms);
            count == 0 || maximum_ends[count - 1] <= turn.start_ms
        })
        .copied()
        .collect()
}

fn sample_ms(samples: usize) -> u64 {
    (samples as u64).saturating_mul(1000) / SAMPLE_RATE as u64
}

fn model_path(path: &Path) -> Result<String, DiarizeError> {
    let value = path.to_str().ok_or(DiarizeError::InvalidModelPath)?;
    if !path.is_absolute() || value.contains('\0') || value.len() > 4096 || !path.is_file() {
        return Err(DiarizeError::InvalidModelPath);
    }
    Ok(value.into())
}
fn embedding_config(path: &Path, threads: u8) -> Result<SpeakerEmbeddingExtractorConfig, DiarizeError> {
    Ok(SpeakerEmbeddingExtractorConfig {
        model: Some(model_path(path)?),
        num_threads: i32::from(threads),
        ..Default::default()
    })
}
fn check_cancel(cancelled: &AtomicBool) -> Result<(), DiarizeError> {
    if cancelled.load(Ordering::Relaxed) {
        Err(DiarizeError::Cancelled)
    } else {
        Ok(())
    }
}
fn validate_audio(samples: &[f32], maximum: usize) -> Result<(), DiarizeError> {
    if samples.len() > maximum {
        return Err(DiarizeError::AudioTooLong);
    }
    if samples
        .iter()
        .any(|sample| !sample.is_finite() || sample.abs() > 1.0)
    {
        return Err(DiarizeError::InvalidAudio);
    }
    Ok(())
}
fn normalize(vector: &mut [f32]) -> Result<(), DiarizeError> {
    if vector.is_empty() || vector.len() > 4096 || vector.iter().any(|v| !v.is_finite()) {
        return Err(DiarizeError::InvalidOutput);
    }
    let norm = vector
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm <= f64::EPSILON {
        return Err(DiarizeError::InvalidOutput);
    }
    #[allow(clippy::cast_possible_truncation)] // normalized components bounded to [-1,1]
    for value in vector {
        *value = (f64::from(*value) / norm) as f32;
    }
    Ok(())
}
fn milliseconds(seconds: f32, samples: usize) -> Result<u64, DiarizeError> {
    #[allow(clippy::cast_precision_loss)] // input is <= two hours
    let duration = samples as f64 / SAMPLE_RATE as f64;
    if !seconds.is_finite() || seconds < 0. || f64::from(seconds) > duration + 0.05 {
        return Err(DiarizeError::InvalidOutput);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    // finite, bounded and nonnegative
    Ok((f64::from(seconds).min(duration) * 1000.).round() as u64)
}
fn sample_offset(ms: u64) -> Result<usize, DiarizeError> {
    usize::try_from(ms)
        .ok()
        .and_then(|v| v.checked_mul(SAMPLE_RATE / 1000))
        .ok_or(DiarizeError::InvalidOutput)
}
fn union_speech(turns: &[Turn]) -> u64 {
    let mut spans: Vec<_> = turns.iter().map(|t| (t.start_ms, t.end_ms)).collect();
    spans.sort_unstable();
    let (mut total, mut until) = (0_u64, 0);
    for (start, end) in spans {
        total += end.saturating_sub(start.max(until));
        until = until.max(end);
    }
    total
}
