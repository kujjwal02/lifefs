//! Each stem's reader-side state: the drain from its ring into the segment, its loss counters
//! and its delivery times.

use std::time::{Duration, Instant};

use capture::{BufferStamp, MicStream, Stem, StemLosses, StemReader};
use stem_writer::{Segment, SegmentEvent};

use super::{SegmentError, SegmentObserver, StemStart, mic_route};
use crate::devices::{DeliveredRate, Delivery};

/// One stem's reader-side state: the reused drain buffers and the ring's loss counters.
pub(super) struct RecordStem {
    pub(super) stem: Stem,
    pub(super) stamps: Vec<BufferStamp>,
    pub(super) samples: Vec<f32>,
    /// The current reader's losses.
    pub(super) losses: StemLosses,
    /// Losses of the readers this stem used before the current one.
    pub(super) earlier_losses: StemLosses,
    pub(super) dropped_samples_at_start: Option<u64>,
    /// Samples at the start of the current reader's stream that a mic takeover dropped. The
    /// reader's stamps count them; the writer must not.
    pub(super) index_offset: u64,
    /// Host time where the newest buffer ended.
    pub(super) last_end_ns: Option<u64>,
    pub(super) first_delivery: Option<Instant>,
    pub(super) last_delivery: Option<Instant>,
    /// The current reader's first delivery.
    pub(super) reader_first_delivery: Option<Instant>,
    /// When a drain last held a sample that is not exactly zero.
    pub(super) last_non_zero_at: Option<Instant>,
    /// The current run of zeros already had its permission check.
    pub(super) is_zero_run_checked: bool,
    pub(super) peak: f32,
    /// The peak of the newest drain alone.
    pub(super) drain_peak: f32,
    /// Set when the stem's file could not be added. The ring is still drained and discarded.
    pub(super) is_stopped: bool,
    pub(super) is_start_reported: bool,
    /// The first buffer, until the loop hands it to the observer.
    pub(super) pending_start: Option<StemStart>,
    /// Events from adding the stem, until the loop hands them to the observer.
    pub(super) pending_events: Vec<SegmentEvent>,
}

impl RecordStem {
    pub(super) fn new(stem: Stem) -> Self {
        Self {
            stem,
            stamps: Vec::new(),
            samples: Vec::new(),
            losses: StemLosses::default(),
            earlier_losses: StemLosses::default(),
            dropped_samples_at_start: None,
            index_offset: 0,
            last_end_ns: None,
            first_delivery: None,
            last_delivery: None,
            reader_first_delivery: None,
            last_non_zero_at: None,
            is_zero_run_checked: false,
            peak: 0.0,
            drain_peak: 0.0,
            is_stopped: false,
            is_start_reported: false,
            pending_start: None,
            pending_events: Vec::new(),
        }
    }

    /// Moves everything queued in the ring into the segment. Adds the stem's file on the first
    /// drain, when the device's name and rate are known. A stem whose file cannot be added stops
    /// alone, with a `stem_stopped` event; the other stem keeps recording.
    pub(super) fn drain(
        &mut self,
        segment: &mut Segment,
        reader: &mut StemReader,
    ) -> anyhow::Result<()> {
        if !self.is_stopped && !segment.has_stem(self.stem) {
            let format = reader.format();
            if let Err(error) =
                segment.add_stem(self.stem, &format.device_name, format.sample_rate_hz)
            {
                self.is_stopped = true;
                tracing::error!(
                    capture.stem = %self.stem,
                    exception.message = %error,
                    "stem.add_failed"
                );
                self.pending_events.push(SegmentEvent::StemStopped {
                    stem: self.stem,
                    reason: error.to_string(),
                });
            }
        }
        self.stamps.clear();
        self.samples.clear();
        let stamps = &mut self.stamps;
        let samples = &mut self.samples;
        let index_offset = self.index_offset;
        reader.drain(
            |stamp| {
                if let Some(sample_index) = stamp.sample_index.checked_sub(index_offset) {
                    stamps.push(BufferStamp {
                        sample_index,
                        ..stamp
                    });
                }
            },
            |chunk| samples.extend_from_slice(chunk),
        );
        self.losses = reader.losses();
        self.dropped_samples_at_start
            .get_or_insert(self.losses.dropped_samples);
        self.write_drained(segment, &reader.format().device_name)
    }

    /// Writes what `stamps` and `samples` hold, and notes when it arrived.
    pub(super) fn write_drained(
        &mut self,
        segment: &mut Segment,
        device: &str,
    ) -> anyhow::Result<()> {
        let now = Instant::now();
        if let Some(last) = self.stamps.last() {
            self.last_end_ns = Some(crate::devices::buffer_end_ns(last));
        }
        // A buffer with no valid host time has samples but no stamp; it still shows the device
        // delivers.
        if !self.stamps.is_empty() || !self.samples.is_empty() {
            self.last_delivery = Some(now);
            self.first_delivery.get_or_insert(now);
            self.reader_first_delivery.get_or_insert(now);
        }
        #[cfg(debug_assertions)]
        if self.stem == Stem::Mic {
            crate::inject::zero_mic_samples(&mut self.samples);
        }
        self.drain_peak = self
            .samples
            .iter()
            .fold(0.0, |peak, sample| peak.max(sample.abs()));
        self.peak = self.peak.max(self.drain_peak);
        if self.drain_peak > 0.0 {
            self.last_non_zero_at = Some(now);
            self.is_zero_run_checked = false;
        }
        if self.is_stopped {
            return Ok(());
        }
        if !self.is_start_reported
            && let Some(first) = self.stamps.first()
        {
            self.is_start_reported = true;
            self.pending_start = Some(StemStart {
                stem: self.stem,
                device: device.to_owned(),
                rate_hz: first.sample_rate_hz,
                first_host_time_ns: first.host_time_ns,
                mic_route: None,
            });
        }
        segment.note_ring_losses(self.stem, self.total_losses());
        segment.write(self.stem, &self.stamps, &self.samples)?;
        Ok(())
    }

    /// Moves to a new reader: its losses start at 0 and its stamps count from its own start.
    pub(super) fn start_reader(&mut self, index_offset: u64) {
        self.earlier_losses = self.earlier_losses + self.losses;
        self.losses = StemLosses::default();
        self.index_offset = index_offset;
        self.reader_first_delivery = None;
        self.is_zero_run_checked = false;
    }

    /// How long the current reader has delivered only exact zeros, while it still delivers.
    pub(super) fn zero_run(&self, now: Instant) -> Option<Duration> {
        let is_delivering = self
            .last_delivery
            .is_some_and(|at| now.duration_since(at) < Duration::from_secs(1));
        let reader_start = self.reader_first_delivery.filter(|_| is_delivering)?;
        let run_start = self
            .last_non_zero_at
            .map_or(reader_start, |at| at.max(reader_start));
        Some(now.duration_since(run_start))
    }

    pub(super) fn total_losses(&self) -> StemLosses {
        self.earlier_losses + self.losses
    }

    /// Hands the first buffer and any add failure to the observer.
    pub(super) fn report(
        &mut self,
        number: u32,
        observer: &mut impl SegmentObserver,
    ) -> Result<(), SegmentError> {
        if !self.pending_events.is_empty() {
            observer
                .segment_events(number, std::mem::take(&mut self.pending_events))
                .map_err(SegmentError::Report)?;
        }
        if let Some(start) = self.pending_start.take() {
            observer
                .stem_started(number, &start)
                .map_err(SegmentError::Report)?;
        }
        Ok(())
    }
}

/// A stem's reader, or none while its device is closed: after a failed reopen, or while no
/// safe mic exists.
pub(super) struct StemFeed {
    pub(super) stem: RecordStem,
    pub(super) reader: Option<StemReader>,
    /// When the current reader's device opened. A device that never delivers stalls from here.
    pub(super) reader_opened_at: Instant,
    /// The name of the device the newest reader came from. `None` before any.
    pub(super) device_name: Option<String>,
    pub(super) delivery: Delivery,
}

impl StemFeed {
    pub(super) fn new(stem: RecordStem, reader: Option<StemReader>) -> Self {
        let delivery = match stem.stem {
            Stem::Remote => Delivery::of_new_tap(),
            Stem::Mic => Delivery::Recorded,
        };
        Self {
            stem,
            device_name: reader
                .as_ref()
                .map(|reader| reader.format().device_name.clone()),
            reader,
            reader_opened_at: Instant::now(),
            delivery,
        }
    }

    pub(super) fn drain(&mut self, segment: &mut Segment) -> anyhow::Result<()> {
        if let Some(reader) = self.reader.as_mut() {
            match self.delivery {
                Delivery::Recorded => return self.stem.drain(segment, reader),
                Delivery::Discarded => reader.drain(|_| {}, |_| {}),
            }
        }
        // The rate check reads `stamps` after each drain; old ones would count twice.
        self.stem.stamps.clear();
        self.stem.samples.clear();
        self.stem.drain_peak = 0.0;
        Ok(())
    }
}

/// Both stems' feeds, and the tap's delivered-rate check.
pub(super) struct Feeds {
    pub(super) mic: StemFeed,
    pub(super) remote: Option<StemFeed>,
    pub(super) remote_rate: DeliveredRate,
    /// The mic's peak since the tap's current run of zeros began: a voice then means the tap
    /// should have heard something.
    pub(super) mic_peak_in_remote_zeros: f32,
}

impl Feeds {
    pub(super) fn drain(&mut self, segment: &mut Segment) -> anyhow::Result<()> {
        self.mic.drain(segment)?;
        if let Some(remote) = self.remote.as_mut() {
            remote.drain(segment)?;
            self.remote_rate.observe(&remote.stem.stamps);
        }
        Ok(())
    }

    /// Hands each stem's first buffer and add failures to the observer. `mic` is the open mic
    /// stream, whose pick goes with the mic's first buffer.
    pub(super) fn report(
        &mut self,
        number: u32,
        observer: &mut impl SegmentObserver,
        mic: Option<&MicStream>,
    ) -> Result<(), SegmentError> {
        if let Some(start) = self.mic.stem.pending_start.as_mut() {
            start.mic_route = mic.map(|stream| mic_route(stream.pick()));
        }
        self.mic.stem.report(number, observer)?;
        if let Some(remote) = self.remote.as_mut() {
            remote.stem.report(number, observer)?;
        }
        Ok(())
    }
}
