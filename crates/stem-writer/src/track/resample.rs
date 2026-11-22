//! Resampling a stem's input to 16 kHz, one epoch per stretch of constant input rate.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use super::StemTrack;
use super::steering::STEERING_LIMIT;
use crate::manifest::RateRecord;
use crate::wav::SampleOrigin;
use crate::{OUTPUT_RATE_HZ, StemWriterError};

/// Input frames per resampler call: 21 ms at 48 kHz.
pub(super) const RESAMPLER_CHUNK_FRAMES: usize = 1_024;

/// 128 taps reject aliasing well for speech at 16 kHz and cost about half of the 256-tap default.
pub(super) const SINC_LEN_TAPS: usize = 128;

/// The resampler for one stretch of constant input rate.
pub(super) struct RateEpoch {
    pub(super) rate_hz: u32,
    pub(super) resampler: Async<f32>,
    /// File position, in output samples, where this stretch begins.
    pub(super) start_sample: u64,
    /// Output samples the queued input will make, at the steering ratio it was queued under.
    pub(super) out_position: f64,
    /// Output samples this stretch has put in the file.
    pub(super) samples_out: u64,
    /// Output samples still to discard: the resampler's start-up delay.
    pub(super) delay_left: usize,
    pub(super) queued: Vec<f32>,
}

impl RateEpoch {
    pub(super) fn new(
        rate_hz: u32,
        start_sample: u64,
        relative_ratio: f64,
    ) -> Result<Self, StemWriterError> {
        let parameters =
            SincInterpolationParameters::new(SINC_LEN_TAPS, WindowFunction::BlackmanHarris2)
                .interpolation(SincInterpolationType::Cubic);
        let mut resampler = Async::<f32>::new_sinc(
            base_ratio(rate_hz),
            1.0 + 2.0 * STEERING_LIMIT,
            &parameters,
            RESAMPLER_CHUNK_FRAMES,
            1,
            FixedAsync::Input,
        )
        .map_err(|source| StemWriterError::ResamplerSetup { rate_hz, source })?;
        resampler
            .set_resample_ratio_relative(relative_ratio, false)
            .map_err(|source| StemWriterError::Resample { source })?;
        let delay_left = resampler.output_delay();
        Ok(Self {
            rate_hz,
            resampler,
            start_sample,
            out_position: 0.0,
            samples_out: 0,
            delay_left,
            queued: Vec::with_capacity(RESAMPLER_CHUNK_FRAMES * 2),
        })
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a non-negative sample count far below 2^52"
    )]
    pub(super) fn samples_out_due(&self) -> u64 {
        self.out_position.round().max(0.0) as u64
    }
}

impl StemTrack {
    pub(super) fn switch_rate(&mut self, rate_hz: u32) -> Result<(), StemWriterError> {
        let old_rate_hz = self.epoch.rate_hz;
        let is_file_empty = self.wav.samples_written() == 0 && self.epoch.queued.is_empty();
        self.close_epoch()?;
        self.epoch = RateEpoch::new(
            rate_hz,
            self.wav.samples_written(),
            1.0 + self.steering.stretch,
        )?;
        self.output_scratch
            .resize(self.epoch.resampler.output_frames_max(), 0.0);
        let start_ms = self.position_ms();
        tracing::info!(
            capture.stem = %self.stem,
            audio.sample_rate_hz = rate_hz,
            audio.previous_sample_rate_hz = old_rate_hz,
            stem.position_ms = start_ms,
            "stem.rate_changed"
        );
        // A rate known before any audio replaces the opened rate rather than adding a stretch.
        if let Some(last) = self.rates_in.last_mut()
            && is_file_empty
        {
            last.rate_hz = rate_hz;
        } else {
            self.rates_in.push(RateRecord { start_ms, rate_hz });
        }
        Ok(())
    }

    pub(super) fn feed(&mut self, samples: &[f32]) -> Result<(), StemWriterError> {
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        self.peak_recent = self.peak_recent.max(peak);
        self.peak = self.peak.max(peak);
        self.samples_in += samples.len() as u64;
        self.queue_input(samples.iter().copied())
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "one drain's sample count is far below 2^52"
    )]
    pub(super) fn queue_input(
        &mut self,
        samples: impl Iterator<Item = f32>,
    ) -> Result<(), StemWriterError> {
        let before = self.epoch.queued.len();
        self.epoch.queued.extend(samples);
        let added = self.epoch.queued.len() - before;
        self.epoch.out_position +=
            added as f64 * base_ratio(self.epoch.rate_hz) * (1.0 + self.steering.stretch);
        while self.epoch.queued.len() >= self.epoch.resampler.input_frames_next() {
            self.resample_chunk()?;
        }
        Ok(())
    }

    /// Runs one resampler call on a full chunk at the front of the queue.
    pub(super) fn resample_chunk(&mut self) -> Result<(), StemWriterError> {
        let needed = self.epoch.resampler.input_frames_next();
        // The caller checks that the queue holds a full chunk.
        let chunk = self
            .epoch
            .queued
            .get(..needed)
            .unwrap_or(&self.epoch.queued);
        let produced = run_resampler(&mut self.epoch.resampler, chunk, &mut self.output_scratch)?;
        self.epoch.queued.drain(..needed);
        self.emit(produced, None)
    }

    /// Flushes the resampler's tail so the stretch holds exactly its due samples, keeping every
    /// later sample at its host time.
    pub(super) fn close_epoch(&mut self) -> Result<(), StemWriterError> {
        let due = self.epoch.samples_out_due();
        let needed = self.epoch.resampler.input_frames_next();
        let mut padded = vec![0.0; needed];
        // The queue holds under one chunk, and the delay is a fraction of one: a few calls. The
        // bound guards a resampler that stops producing.
        let mut calls_left = 8;
        while self.epoch.samples_out < due && calls_left > 0 {
            calls_left -= 1;
            let take = self.epoch.queued.len().min(needed);
            padded.fill(0.0);
            for (slot, sample) in padded.iter_mut().zip(self.epoch.queued.drain(..take)) {
                *slot = sample;
            }
            let produced =
                run_resampler(&mut self.epoch.resampler, &padded, &mut self.output_scratch)?;
            self.emit(produced, Some(due))?;
        }
        // Input still queued once the due count is out is under one output sample: the gap
        // between the steering ratio a sample was queued under and the one it ran under.
        self.epoch.queued.clear();
        Ok(())
    }

    /// Puts the first `produced` scratch samples in the file after the resampler's start-up
    /// delay, and never past `due` samples for the stretch.
    pub(super) fn emit(
        &mut self,
        produced: usize,
        due: Option<u64>,
    ) -> Result<(), StemWriterError> {
        let skip = self.epoch.delay_left.min(produced);
        self.epoch.delay_left -= skip;
        let room = due.map_or(usize::MAX, |due| {
            usize::try_from(due.saturating_sub(self.epoch.samples_out)).unwrap_or(usize::MAX)
        });
        let keep = (produced - skip).min(room);
        self.epoch.samples_out += keep as u64;
        let kept = self
            .output_scratch
            .get(skip..skip + keep)
            .unwrap_or(&self.output_scratch);
        self.wav.write(kept, SampleOrigin::Captured)
    }
}

pub(super) fn run_resampler(
    resampler: &mut Async<f32>,
    input_frames: &[f32],
    scratch: &mut [f32],
) -> Result<usize, StemWriterError> {
    let input = InterleavedSlice::new(input_frames, 1, input_frames.len())
        .map_err(|source| StemWriterError::BufferShape { source })?;
    let scratch_len = scratch.len();
    let mut output = InterleavedSlice::new_mut(scratch, 1, scratch_len)
        .map_err(|source| StemWriterError::BufferShape { source })?;
    let (_, produced) = resampler
        .process_into_buffer(&input, &mut output, None)
        .map_err(|source| StemWriterError::Resample { source })?;
    Ok(produced)
}

pub(super) fn base_ratio(rate_hz: u32) -> f64 {
    f64::from(OUTPUT_RATE_HZ) / f64::from(rate_hz.max(1))
}
