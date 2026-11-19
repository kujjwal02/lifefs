use sherpa_onnx::FastClusteringConfig;

use crate::DEFAULT_CLUSTER_THRESHOLD;

/// Native inference and validation errors; never include file contents or paths.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DiarizeError {
    /// Path is not an existing absolute UTF-8 file or contains a NUL.
    #[error("Choose an existing local model file.")]
    InvalidModelPath,
    /// Native library could not load the supplied model.
    #[error("The local speaker model could not be loaded.")]
    ModelLoad,
    /// Thread count, threshold or speaker count is outside its bound.
    #[error("Speaker inference options are invalid.")]
    InvalidOptions,
    /// Waveform contains non-finite samples or values outside [-1,1].
    #[error("Audio must be finite mono samples in the range -1 to 1.")]
    InvalidAudio,
    /// Waveform exceeds the documented duration limit.
    #[error("Audio exceeds the speaker inference duration limit.")]
    AudioTooLong,
    /// Clip is too short or silent.
    #[error("The clip does not contain enough clean speech for a voice embedding.")]
    InsufficientSpeech,
    /// Cooperative cancellation requested; partial results are discarded.
    #[error("Speaker inference was cancelled.")]
    Cancelled,
    /// Native call returned no result.
    #[error("The local speaker model could not process this audio.")]
    Inference,
    /// Untrusted native output violates bounds.
    #[error("The local speaker model returned an invalid result.")]
    InvalidOutput,
}

/// Exactly one clustering policy, avoiding contradictory count/threshold options.
#[derive(Debug, Clone, Copy)]
pub enum Clustering {
    /// Cosine distance in [0,1]; higher merges more speakers.
    Threshold(f32),
    /// Known count in 1..=64.
    KnownSpeakers(u8),
}
impl Clustering {
    pub(crate) fn config(self) -> Result<FastClusteringConfig, DiarizeError> {
        let mut config = FastClusteringConfig::default();
        match self {
            Self::Threshold(value) if value.is_finite() && (0.0..=1.0).contains(&value) => {
                config.threshold = value;
            }
            Self::KnownSpeakers(value) if (1..=64).contains(&value) => {
                config.num_clusters = i32::from(value);
            }
            _ => return Err(DiarizeError::InvalidOptions),
        }
        Ok(config)
    }
}
/// Per-job diarization controls.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Threshold or known speaker count.
    pub clustering: Clustering,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            clustering: Clustering::Threshold(DEFAULT_CLUSTER_THRESHOLD),
        }
    }
}
/// Honest stage-level progress (the native whole-file call has no safe Rust callback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Segmentation, embeddings used in clustering, and clustering (one native call).
    Clustering,
    /// Per-speaker clean-turn centroid extraction.
    Embeddings,
    /// All results validated.
    Complete,
}
/// Completed work units within a stage, never an invented wall-clock percentage.
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    /// Current stage.
    pub stage: Stage,
    /// Completed units.
    pub completed: u32,
    /// Total units, zero for empty audio.
    pub total: u32,
}
/// One diarized interval; worker-local processing output, not a second RPC contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    /// Start offset in recording-relative milliseconds.
    pub start_ms: u64,
    /// End offset in recording-relative milliseconds.
    pub end_ms: u64,
    /// Zero-based index into the canonical speaker order.
    pub speaker: u32,
}
/// Cluster embedding used for later identification.
#[derive(Clone)]
pub struct DiarizedSpeaker {
    /// Zero-based cluster index, in first-appearance order.
    pub index: u32,
    /// Unit-norm centroid, or empty if no clean >=1.5 s turn exists. No Debug for biometrics.
    pub embedding: Vec<f32>,
    /// Union speech duration in milliseconds, not double-counting same-cluster overlaps.
    pub speech_ms: u64,
}
/// Validated native inference output, translated into the worker protocol by its caller.
#[derive(Default, Clone)]
pub struct Diarization {
    /// All turns in chronological order. Cross-speaker overlap is retained.
    pub turns: Vec<Turn>,
    /// Speakers in first-appearance order.
    pub speakers: Vec<DiarizedSpeaker>,
}
