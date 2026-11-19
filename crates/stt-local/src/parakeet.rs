//! `NeMo` TDT inference through the official sherpa-onnx safe wrapper.

use crate::{InferenceError, MAX_CHUNK_SAMPLES, milliseconds, validate_samples};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::Path;

/// A timed lexical word, not a tokenizer piece.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TimedWord {
    /// Milliseconds from the start of the audio given.
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    pub(crate) text: String,
}

/// One stretch of recognised speech.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpeechSegment {
    /// Milliseconds from the start of the audio given.
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    pub(crate) text: String,
    /// True lexical word timing when the model gave it, never invented by splitting text equally.
    pub(crate) words: Option<Vec<TimedWord>>,
}

impl SpeechSegment {
    pub(crate) fn shift(&mut self, offset_ms: u64) {
        self.start_ms += offset_ms;
        self.end_ms += offset_ms;
        if let Some(words) = &mut self.words {
            for word in words {
                word.start_ms += offset_ms;
                word.end_ms += offset_ms;
            }
        }
    }
}

/// Warm offline Parakeet TDT model. No network, model switching or global state.
pub(crate) struct TdtRecognizer {
    recognizer: OfflineRecognizer,
}

impl TdtRecognizer {
    /// Load a verified catalogue model directory.
    pub(crate) fn load(directory: &Path) -> Result<Self, InferenceError> {
        let file = |name: &str| {
            let path = directory.join(name);
            path.to_str()
                .filter(|s| !s.contains('\0') && path.is_file())
                .map(str::to_owned)
                .ok_or(InferenceError::ModelFailed)
        };
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: Some(file("encoder.int8.onnx")?),
            decoder: Some(file("decoder.int8.onnx")?),
            joiner: Some(file("joiner.int8.onnx")?),
        };
        config.model_config.tokens = Some(file("tokens.txt")?);
        config.model_config.model_type = Some("nemo_transducer".to_owned());
        config.model_config.provider = Some("cpu".to_owned());
        config.model_config.num_threads = 4;
        config.decoding_method = Some("greedy_search".to_owned());
        Ok(Self {
            recognizer: OfflineRecognizer::create(&config).ok_or(InferenceError::ModelFailed)?,
        })
    }

    /// Decode finite 16 kHz mono audio in windows of at most 30 s.
    pub(crate) fn transcribe(&self, samples: &[f32]) -> Result<Vec<SpeechSegment>, InferenceError> {
        validate_samples(samples)?;
        let mut segments = Vec::new();
        for (index, chunk) in samples.chunks(MAX_CHUNK_SAMPLES).enumerate() {
            let stream = self.recognizer.create_stream();
            stream.accept_waveform(16000, chunk);
            self.recognizer.decode(&stream);
            let decoded = stream.get_result().ok_or(InferenceError::ModelFailed)?;
            if decoded.text.len() > 256 * 1024 || decoded.tokens.len() > 32768 {
                return Err(InferenceError::ModelFailed);
            }
            let offset = milliseconds(index * MAX_CHUNK_SAMPLES);
            if !decoded.text.trim().is_empty() {
                let words = lexical_words(
                    &decoded.tokens,
                    decoded.timestamps.as_deref(),
                    decoded.durations.as_deref(),
                    milliseconds(chunk.len()),
                    offset,
                );
                segments.push(SpeechSegment {
                    start_ms: offset,
                    end_ms: offset + milliseconds(chunk.len()),
                    text: decoded.text.trim().to_owned(),
                    words,
                });
            }
        }
        Ok(segments)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "finite nonnegative native seconds are rounded to millisecond offsets"
)]
fn lexical_words(
    tokens: &[String],
    times: Option<&[f32]>,
    durations: Option<&[f32]>,
    end_ms: u64,
    offset: u64,
) -> Option<Vec<TimedWord>> {
    let times = times?;
    if times.len() != tokens.len()
        || times.iter().any(|t| !t.is_finite() || *t < 0.0)
        || !times.is_sorted()
    {
        return None;
    }
    let mut words: Vec<TimedWord> = Vec::new();
    for (index, (token, time)) in tokens.iter().zip(times).enumerate() {
        let start = (f64::from(*time) * 1000.0).round() as u64;
        let end = durations
            .and_then(|d| d.get(index))
            .filter(|d| d.is_finite() && **d >= 0.0)
            .map_or_else(
                || {
                    times
                        .get(index + 1)
                        .map_or(end_ms, |t| (f64::from(*t) * 1000.0).round() as u64)
                },
                |d| start.saturating_add((f64::from(*d) * 1000.0).round() as u64),
            )
            .min(end_ms);
        let boundary = token.starts_with(['▁', ' ']);
        let text = token.trim_start_matches(['▁', ' ']);
        if text.is_empty() {
            continue;
        }
        if !boundary && let Some(last) = words.last_mut() {
            last.text.push_str(text);
            last.end_ms = offset + end;
            continue;
        }
        words.push(TimedWord {
            start_ms: offset + start.min(end),
            end_ms: offset + end,
            text: text.to_owned(),
        });
    }
    Some(words)
}
