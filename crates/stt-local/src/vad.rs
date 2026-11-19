//! Silero speech boundaries.

use crate::{InferenceError, MAX_CHUNK_SAMPLES, validate_samples};
use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};
use std::{ops::Range, path::Path};

/// Samples of context kept on each side of a detected stretch (0.1 s).
const CONTEXT_SAMPLES: usize = 1600;

/// Stateful Silero detector; only feed finite normalized 16 kHz mono samples.
pub(crate) struct Silero {
    detector: VoiceActivityDetector,
}

impl Silero {
    /// Load the pinned Silero ONNX file. Its ring buffer is bounded to 60 seconds.
    pub(crate) fn load(path: &Path) -> Result<Self, InferenceError> {
        let model = path
            .to_str()
            .filter(|p| !p.contains('\0') && path.is_file())
            .ok_or(InferenceError::ModelFailed)?;
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(model.to_owned()),
                threshold: 0.5,
                min_silence_duration: 0.5,
                min_speech_duration: 0.15,
                window_size: 512,
                max_speech_duration: 28.0,
            },
            sample_rate: 16000,
            num_threads: 1,
            provider: Some("cpu".to_owned()),
            ..Default::default()
        };
        Ok(Self {
            detector: VoiceActivityDetector::create(&config, 60.0)
                .ok_or(InferenceError::ModelFailed)?,
        })
    }

    /// Detect speech with small context padding; split any native overshoot at the hard 30 s cap.
    pub(crate) fn regions(&mut self, samples: &[f32]) -> Result<Vec<Range<usize>>, InferenceError> {
        validate_samples(samples)?;
        self.detector.reset();
        let mut ranges = Vec::new();
        for chunk in samples.chunks(512) {
            self.detector.accept_waveform(chunk);
            self.drain_ranges(samples.len(), &mut ranges)?;
        }
        self.detector.flush();
        self.drain_ranges(samples.len(), &mut ranges)?;
        Ok(ranges)
    }

    fn drain_ranges(
        &self,
        length: usize,
        ranges: &mut Vec<Range<usize>>,
    ) -> Result<(), InferenceError> {
        while let Some(segment) = self.detector.front() {
            let start =
                usize::try_from(segment.start()).map_err(|_| InferenceError::ModelFailed)?;
            let end = start.saturating_add(segment.samples().len()).min(length);
            let start = start
                .saturating_sub(CONTEXT_SAMPLES)
                .max(ranges.last().map_or(0, |r| r.end));
            split_range(
                start..end.saturating_add(CONTEXT_SAMPLES).min(length),
                ranges,
            );
            self.detector.pop();
        }
        Ok(())
    }
}

fn split_range(range: Range<usize>, output: &mut Vec<Range<usize>>) {
    let mut start = range.start;
    while start < range.end {
        let end = start.saturating_add(MAX_CHUNK_SAMPLES).min(range.end);
        output.push(start..end);
        start = end;
    }
}
