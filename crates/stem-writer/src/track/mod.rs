//! One stem's file: resampling to 16 kHz and placing each buffer at its host time.

use std::collections::VecDeque;

use rubato::{Adjustable, Resampler};
use stem_timing::{BufferStamp, Stem, StemLosses};

use crate::manifest::{AheadRecord, DeviceRecord, GapRecord, RateRecord, StemRecord};
use crate::wav::StemWav;
use crate::{OUTPUT_RATE_HZ, SEGMENT_SAMPLE_LIMIT, StemWriterError};

mod gaps;
mod placement;
mod resample;
mod steering;
mod time_units;

use gaps::CarriedGap;
use placement::AHEAD_CLOSED_NS;
use resample::RateEpoch;
use steering::{ClockSteering, StallDetector};
use time_units::{ms_from_ns, ns_for_samples, signed_ns, whole_ns};

/// What a stem's file holds so far.
#[derive(Debug, Clone)]
pub struct StemProgress {
    pub stem: Stem,
    pub file: String,
    /// 16 kHz samples in the file, silence included.
    pub samples_written: u64,
    /// Input samples taken from the device so far.
    pub samples_in: u64,
    pub rate_in_hz: u32,
    pub first_host_time_ns: Option<u64>,
    pub gap_count: usize,
    pub gap_total_ms: f64,
    pub gap_largest_ms: f64,
    /// Host time minus file position at the newest stamp. Positive: the file trails host time.
    pub drift_ms: Option<f64>,
    /// Steering's stretch of the audio, in parts per million.
    pub steering_ppm: f64,
    pub ahead_count: usize,
    /// Largest input sample magnitude since the last `take_progress`.
    pub peak_recent: f32,
    /// Largest input sample magnitude in the whole stem.
    pub peak: f32,
    pub stopped_by: Option<String>,
}

pub(crate) struct StemTrack {
    stem: Stem,
    file: String,
    wav: StemWav,
    epoch: RateEpoch,
    steering: ClockSteering,
    stalls: StallDetector,
    samples_in: u64,
    /// Host time of the file's first sample.
    anchor_host_ns: Option<u64>,
    /// Input samples received and not yet written, waiting for the stamp that places them.
    held: Vec<f32>,
    /// Stream index of `held[0]`.
    held_start_index: u64,
    pending: VecDeque<BufferStamp>,
    newest_stamp: Option<BufferStamp>,
    /// Stream index where the newest buffer's accepted samples end, and how many it lost there.
    pending_loss: Option<(u64, u64)>,
    /// Frames the newest buffer lost that get filled at their own spot, so the next stall step
    /// does not count them again.
    newest_loss_frames: u64,
    /// Set by a device switch: the next gap is the time between the devices.
    is_after_switch: bool,
    devices: Vec<DeviceRecord>,
    rates_in: Vec<RateRecord>,
    gaps: Vec<GapRecord>,
    new_gaps: Vec<GapRecord>,
    runs_ahead: Vec<AheadRecord>,
    /// Index into `runs_ahead` of the span still running.
    open_ahead: Option<usize>,
    /// The lead a rotation took from the old file's run ahead, for the new file's first span.
    carried_lead_ns: Option<i128>,
    carried_gap: Option<CarriedGap>,
    /// Host time minus file position at the newest stamp, unfiltered.
    drift_ns: Option<i128>,
    ring_losses: StemLosses,
    output_scratch: Vec<f32>,
    peak_recent: f32,
    peak: f32,
    stopped_by: Option<String>,
}

impl StemTrack {
    pub(crate) fn create(
        stem: Stem,
        file: String,
        path: &std::path::Path,
        device: String,
        opened_rate_hz: u32,
    ) -> Result<Self, StemWriterError> {
        if opened_rate_hz == 0 {
            return Err(StemWriterError::ZeroRate { stem });
        }
        let wav = StemWav::create(path)?;
        let epoch = RateEpoch::new(opened_rate_hz, 0, 1.0)?;
        let output_scratch = vec![0.0; epoch.resampler.output_frames_max()];
        Ok(Self {
            stem,
            file,
            wav,
            epoch,
            steering: ClockSteering::default(),
            stalls: StallDetector::default(),
            samples_in: 0,
            anchor_host_ns: None,
            held: Vec::new(),
            held_start_index: 0,
            pending: VecDeque::new(),
            newest_stamp: None,
            pending_loss: None,
            newest_loss_frames: 0,
            is_after_switch: false,
            devices: vec![DeviceRecord {
                start_ms: 0.0,
                name: device,
            }],
            rates_in: vec![RateRecord {
                start_ms: 0.0,
                rate_hz: opened_rate_hz,
            }],
            gaps: Vec::new(),
            new_gaps: Vec::new(),
            runs_ahead: Vec::new(),
            open_ahead: None,
            carried_lead_ns: None,
            carried_gap: None,
            drift_ns: None,
            ring_losses: StemLosses::default(),
            output_scratch,
            peak_recent: 0.0,
            peak: 0.0,
            stopped_by: None,
        })
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped_by.is_some()
    }

    pub(crate) fn stop(&mut self, reason: String) {
        self.stopped_by = Some(reason);
        self.held.clear();
        self.pending.clear();
    }

    /// Takes one drain's stamps and samples. Each stamp refers to samples given in this call or
    /// an earlier one, as `StemReader::drain` guarantees.
    pub(crate) fn write(
        &mut self,
        stamps: &[BufferStamp],
        samples: &[f32],
    ) -> Result<(), StemWriterError> {
        self.pending.extend(stamps.iter().copied());
        self.held.extend_from_slice(samples);
        self.place_held()
    }

    pub(crate) fn note_ring_losses(&mut self, losses: StemLosses) {
        self.ring_losses = losses;
    }

    pub(crate) fn take_new_gaps(&mut self) -> Vec<GapRecord> {
        std::mem::take(&mut self.new_gaps)
    }

    /// Writes all held audio of the old device, then starts a new stream: its sample index
    /// starts again at 0 and its clock gets fresh steering. The anchor stays.
    pub(crate) fn switch_device(
        &mut self,
        device: String,
        rate_hz: u32,
    ) -> Result<(), StemWriterError> {
        if rate_hz == 0 {
            return Err(StemWriterError::ZeroRate { stem: self.stem });
        }
        self.write_everything_held()?;
        self.pending.clear();
        self.held_start_index = 0;
        self.newest_stamp = None;
        self.pending_loss = None;
        self.newest_loss_frames = 0;
        self.steering = ClockSteering::default();
        self.stalls = StallDetector::default();
        self.epoch
            .resampler
            .set_resample_ratio_relative(1.0, true)
            .map_err(|source| StemWriterError::Resample { source })?;
        if rate_hz != self.epoch.rate_hz {
            self.switch_rate(rate_hz)?;
        }
        let start_ms = self.position_ms();
        tracing::info!(
            capture.stem = %self.stem,
            audio.sample_rate_hz = rate_hz,
            stem.position_ms = start_ms,
            "stem.device_switched"
        );
        self.devices.push(DeviceRecord {
            start_ms,
            name: device,
        });
        self.is_after_switch = true;
        Ok(())
    }

    /// Makes the samples durable, then the header.
    pub(crate) fn sync(&mut self) -> Result<(), StemWriterError> {
        self.wav.sync()
    }

    /// Writes every held sample, flushes the resampler and syncs the file.
    pub(crate) fn finish(&mut self) -> Result<(), StemWriterError> {
        if !self.is_stopped() {
            self.write_everything_held()?;
            self.close_epoch()?;
        }
        self.wav.sync()
    }

    pub(crate) fn is_full(&self) -> bool {
        self.wav.samples_written() >= SEGMENT_SAMPLE_LIMIT
    }

    /// Ends this file at the current position: the resampler's tail goes in, an open run ahead
    /// closes with the lead it still has, and the file is synced. `record` then lists it.
    pub(crate) fn end_file(&mut self) -> Result<(), StemWriterError> {
        self.close_epoch()?;
        if let Some(index) = self.open_ahead.take() {
            let lead_ns = (-self.filtered_drift_ns().unwrap_or(0)).max(0);
            self.close_ahead(index, lead_ns);
            self.carried_lead_ns = Some(lead_ns);
        }
        self.wav.sync()
    }

    /// Opens the next file where the ended one stopped. The stream, its anchor in host time and
    /// its steering carry over. A lead left from a run ahead opens the new file's first span, and
    /// silence that did not fit opens the file.
    pub(crate) fn start_file(
        &mut self,
        file: String,
        path: &std::path::Path,
    ) -> Result<(), StemWriterError> {
        let wav = StemWav::create(path)?;
        let ended_ns = whole_ns(ns_for_samples(self.wav.samples_written(), OUTPUT_RATE_HZ));
        let new_anchor = self.anchor_host_ns.map(|anchor_ns| anchor_ns + ended_ns);
        self.wav = wav;
        self.file = file;
        self.anchor_host_ns = new_anchor;
        let rate_hz = self.epoch.rate_hz;
        let device = self
            .devices
            .last()
            .map(|device| device.name.clone())
            .unwrap_or_default();
        self.devices = vec![DeviceRecord {
            start_ms: 0.0,
            name: device,
        }];
        self.rates_in = vec![RateRecord {
            start_ms: 0.0,
            rate_hz,
        }];
        self.gaps.clear();
        self.runs_ahead.clear();
        if let Some(lead_ns) = self.carried_lead_ns.take()
            && lead_ns > AHEAD_CLOSED_NS
        {
            self.open_ahead_span(lead_ns, new_anchor.unwrap_or(0));
        }
        if let Some(carried) = self.carried_gap.take() {
            self.write_gap_silence(carried.gap, carried.samples)?;
        }
        self.epoch = RateEpoch::new(
            rate_hz,
            self.wav.samples_written(),
            1.0 + self.steering.stretch,
        )?;
        Ok(())
    }

    /// The stem as the manifest lists it, with the header's sample count from the last sync.
    pub(crate) fn record(&self, started_at: Option<jiff::Timestamp>) -> StemRecord {
        let synced = self.wav.synced_samples();
        let last_host_time_ns = self.anchor_host_ns.map(|anchor_ns| {
            let file_end_ns =
                signed_ns(u128::from(anchor_ns) + ns_for_samples(synced, OUTPUT_RATE_HZ));
            u64::try_from(file_end_ns + self.filtered_drift_ns().unwrap_or(0)).unwrap_or(anchor_ns)
        });
        StemRecord {
            stem: self.stem,
            file: self.file.clone(),
            first_host_time_ns: self.anchor_host_ns,
            started_at,
            last_host_time_ns,
            sample_rate_hz: OUTPUT_RATE_HZ,
            samples_written: synced,
            devices: self.devices.clone(),
            rates_in: self.rates_in.clone(),
            gaps: self.gaps.clone(),
            runs_ahead: self.runs_ahead.clone(),
            ring_losses: self.ring_losses,
            stopped_by: self.stopped_by.clone(),
            repair: None,
            cut: None,
        }
    }

    pub(crate) fn first_host_time_ns(&self) -> Option<u64> {
        self.anchor_host_ns
    }

    pub(crate) fn progress(&self) -> StemProgress {
        StemProgress {
            stem: self.stem,
            file: self.file.clone(),
            samples_written: self.wav.samples_written(),
            samples_in: self.samples_in,
            rate_in_hz: self.epoch.rate_hz,
            first_host_time_ns: self.anchor_host_ns,
            gap_count: self.gaps.len(),
            gap_total_ms: self
                .gaps
                .iter()
                .fold(0.0, |total, gap| total + gap.length_ms),
            gap_largest_ms: self
                .gaps
                .iter()
                .map(|gap| gap.length_ms)
                .fold(0.0, f64::max),
            drift_ms: self.filtered_drift_ns().map(ms_from_ns),
            steering_ppm: self.steering.stretch * 1e6,
            ahead_count: self.runs_ahead.len(),
            peak_recent: self.peak_recent,
            peak: self.peak,
            stopped_by: self.stopped_by.clone(),
        }
    }

    pub(crate) fn take_level(&mut self) -> crate::OutputLevel {
        self.wav.take_level()
    }

    pub(crate) fn reset_recent_peak(&mut self) {
        self.peak_recent = 0.0;
    }
}
