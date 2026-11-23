//! Local offline diarization and CAM++ voice vectors through the official sherpa-onnx bindings.
//!
//! Synchronous and blocking: call it on a dedicated inference thread, never on a Tokio reactor.
//! No downloads, persistence, subprocesses, transcript text or person identification live here.

mod bounds;
mod engine;
mod join;
mod pyannote;
mod types;

pub use join::StemSegment;
pub use pyannote::{EmbeddingModelName, Pyannote, PyannoteModels};
pub use types::DiarizeError;

/// Input sample rate the models need (mono, finite f32 in [-1, 1]).
const SAMPLE_RATE: usize = 16_000;
/// The waveform is held in memory, so one stem is capped at two hours.
const MAX_AUDIO_SAMPLES: usize = SAMPLE_RATE * 60 * 60 * 2;
/// Clean speech a useful voice vector needs.
const MIN_EMBEDDING_SAMPLES: usize = SAMPLE_RATE * 3 / 2;
/// Each centroid observation is capped at eight seconds.
const MAX_EMBEDDING_SAMPLES: usize = SAMPLE_RATE * 8;
/// Cosine-distance clustering cutoff: a higher value merges more speakers. See the README.
const CLUSTER_THRESHOLD: f32 = 0.60;
const MAX_TURNS: usize = 100_000;
const MAX_SPEAKERS: usize = 64;
