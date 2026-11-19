//! One open segment of a call: its two stem tracks, its clock readings and its `audio.json`
//! entry.

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use jiff::Timestamp;
use lifefs_core::Platform;
use stem_timing::{BufferStamp, Stem, StemLosses, UtcAnchor};

use crate::folder_lock::FolderLock;
use crate::manifest::{AudioManifest, GapRecord, SegmentRecord, SegmentState};
use crate::track::{StemProgress, StemTrack};
use crate::wav::OutputLevel;
use crate::{
    CHECKPOINT_INTERVAL, StemWriterError, clock_record, highest_segment_number, lock_folder,
    repair, stem_file_name, utc_timestamp,
};

mod rotation;
mod upkeep;

/// Reads the host clock against UTC. The segment reads it at start, at each rotation and at
/// close.
pub type ClockReader = Box<dyn FnMut() -> UtcAnchor + Send>;

/// Something the helper reports to the app.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SegmentEvent {
    Gap {
        stem: Stem,
        #[serde(flatten)]
        gap: GapRecord,
    },
    /// A write to the stem's file failed, or the file reached the WAV size limit. The stem
    /// stopped; the other one keeps recording.
    StemStopped { stem: Stem, reason: String },
    /// A sync or a manifest store failed. The next checkpoint retries it.
    CheckpointFailed { reason: String },
    /// A stem reached `SEGMENT_SAMPLE_LIMIT`, so both stems moved to the next segment.
    Rotated { from_number: u32, to_number: u32 },
}

/// One numbered segment of a call folder, open for writing. Lives on an ordinary thread: never
/// call it from an audio callback.
pub struct Segment {
    folder: PathBuf,
    number: u32,
    read_clock: ClockReader,
    clock: UtcAnchor,
    clock_utc: Timestamp,
    manifest: AudioManifest,
    mic: Option<StemTrack>,
    remote: Option<StemTrack>,
    /// Stems that stopped in an earlier segment of this run. They take no more writes.
    retired: Vec<Stem>,
    events: Vec<SegmentEvent>,
    last_checkpoint: Instant,
    /// Held for the segment's life, so repair never touches the files it writes. Last, so it
    /// drops after the stem files flush their buffers.
    _lock: FolderLock,
}

/// What a finished segment holds.
#[derive(Debug, Clone)]
pub struct SegmentReport {
    pub number: u32,
    pub stems: Vec<StemProgress>,
    /// Events not yet taken when the segment finished.
    pub events: Vec<SegmentEvent>,
}

/// A failed repair leaves the old segment as it was. The number check in `Segment::start` still
/// keeps its files from being written again, so the call records on.
fn repair_earlier_segments(folder: &Path) {
    if let Err(error) = repair::repair_locked(folder) {
        tracing::warn!(
            file.directory = %folder.display(),
            exception.message = %error,
            "repair.failed"
        );
    }
}

impl Segment {
    /// Starts segment `number` of the call folder. The number must be above every segment in
    /// `audio.json` and every `NNN-*.wav` in the folder: a finished segment is never reopened.
    /// `read_clock` gives each segment its clock readings. Takes the folder's lock first, then
    /// repairs any segment an earlier writer left open.
    ///
    /// # Errors
    ///
    /// Fails when another process holds the folder for longer than 3 s, the number is taken, the
    /// folder cannot be read or created, or `audio.json` is unreadable or from a newer schema.
    pub fn start(
        folder: &Path,
        number: u32,
        call_id: &str,
        platform: Platform,
        mut read_clock: ClockReader,
    ) -> Result<Self, StemWriterError> {
        let lock = lock_folder(folder)?;
        repair_earlier_segments(folder);
        let mut manifest = AudioManifest::load_or_new(folder)?;
        let highest = highest_segment_number(folder, &manifest)?;
        if number <= highest {
            return Err(StemWriterError::SegmentNumberTaken {
                folder: folder.to_owned(),
                number,
                highest,
            });
        }
        let clock = read_clock();
        let clock_utc = utc_timestamp(clock.utc)?;
        manifest.segments.push(SegmentRecord {
            number,
            call_id: Some(call_id.to_owned()),
            platform,
            state: SegmentState::Open,
            clock: Some(clock_record(clock, clock_utc)),
            closing_clock: None,
            closed_at: None,
            stems: Vec::new(),
            repair: None,
        });
        manifest.store(folder)?;
        tracing::info!(
            file.directory = %folder.display(),
            segment.number = number,
            call.id = call_id,
            "segment.started"
        );
        Ok(Self {
            folder: folder.to_owned(),
            number,
            read_clock,
            clock,
            clock_utc,
            manifest,
            mic: None,
            remote: None,
            retired: Vec::new(),
            events: Vec::new(),
            last_checkpoint: Instant::now(),
            _lock: lock,
        })
    }

    #[must_use]
    pub fn number(&self) -> u32 {
        self.number
    }

    /// Whether the stem was added in this run, including one that stopped in an earlier segment.
    #[must_use]
    pub fn has_stem(&self, stem: Stem) -> bool {
        let slot = match stem {
            Stem::Mic => &self.mic,
            Stem::Remote => &self.remote,
        };
        slot.is_some() || self.retired.contains(&stem)
    }

    /// Creates the stem's file. `opened_rate_hz` is the rate the device opened at; the stamps'
    /// rates take over from the first buffer.
    ///
    /// # Errors
    ///
    /// Fails when the stem is already in this segment, its file exists, or the rate is 0.
    pub fn add_stem(
        &mut self,
        stem: Stem,
        device: &str,
        opened_rate_hz: u32,
    ) -> Result<(), StemWriterError> {
        if self.has_stem(stem) {
            return Err(StemWriterError::StemAlreadyAdded {
                stem,
                number: self.number,
            });
        }
        let file = stem_file_name(self.number, stem);
        let path = self.folder.join(&file);
        let track = StemTrack::create(stem, file, &path, device.to_owned(), opened_rate_hz)?;
        tracing::info!(
            capture.stem = %stem,
            audio.sample_rate_hz = opened_rate_hz,
            segment.number = self.number,
            "segment.stem_added"
        );
        *self.track_slot(stem) = Some(track);
        self.store_manifest();
        Ok(())
    }

    /// Writes one drain of a stem. Each stamp must refer to samples given in this call or an
    /// earlier one. A failed write stops this stem alone and becomes a `StemStopped` event. A
    /// stem at `SEGMENT_SAMPLE_LIMIT` moves both stems to the next segment.
    ///
    /// # Errors
    ///
    /// Fails only when the stem was never added.
    pub fn write(
        &mut self,
        stem: Stem,
        stamps: &[BufferStamp],
        samples: &[f32],
    ) -> Result<(), StemWriterError> {
        let Some(track) = self.writable_track(stem)? else {
            return Ok(());
        };
        let outcome = track.write(stamps, samples);
        self.collect_gaps(stem);
        if let Err(error) = outcome {
            self.stop_stem(stem, &error);
        }
        // Silence longer than a segment fills one file per rotation. The audio held behind it
        // goes into the new file.
        while self.writing_track(stem).is_some_and(StemTrack::is_full) {
            self.rotate();
            let outcome = self
                .track_slot(stem)
                .as_mut()
                .filter(|track| !track.is_stopped())
                .map(|track| track.write(&[], &[]));
            self.collect_gaps(stem);
            if let Some(Err(error)) = outcome {
                self.stop_stem(stem, &error);
            }
        }
        Ok(())
    }

    /// Moves the stem to a new device whose stream starts again at sample 0, so the new indexes
    /// do not read as drift. The time between the devices becomes a `device_switch` gap.
    ///
    /// # Errors
    ///
    /// Fails only when the stem was never added.
    pub fn switch_device(
        &mut self,
        stem: Stem,
        device: &str,
        rate_hz: u32,
    ) -> Result<(), StemWriterError> {
        let Some(track) = self.writable_track(stem)? else {
            return Ok(());
        };
        let outcome = track.switch_device(device.to_owned(), rate_hz);
        self.collect_gaps(stem);
        if let Err(error) = outcome {
            self.stop_stem(stem, &error);
        }
        Ok(())
    }

    /// Records the capture ring's loss counters, for the manifest.
    pub fn note_ring_losses(&mut self, stem: Stem, losses: StemLosses) {
        if let Some(track) = self.track_slot(stem).as_mut() {
            track.note_ring_losses(losses);
        }
    }

    /// Events since the last call: gaps, stopped stems, failed checkpoints, rotations.
    pub fn take_events(&mut self) -> Vec<SegmentEvent> {
        std::mem::take(&mut self.events)
    }

    /// Runs `checkpoint` once `CHECKPOINT_INTERVAL` has passed since the last one.
    pub fn checkpoint_if_due(&mut self) {
        if self.last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
            self.checkpoint();
        }
    }

    /// Makes both stems durable, samples then header, then replaces `audio.json`. A failure is
    /// logged and becomes a `CheckpointFailed` event; the next checkpoint tries again. A file at
    /// the WAV size limit cannot be retried, so its stem stops.
    pub fn checkpoint(&mut self) {
        self.last_checkpoint = Instant::now();
        for stem in [Stem::Mic, Stem::Remote] {
            let outcome = self
                .track_slot(stem)
                .as_mut()
                .filter(|track| !track.is_stopped())
                .map(StemTrack::sync);
            match outcome {
                Some(Err(error @ StemWriterError::WavFull { .. })) => self.stop_stem(stem, &error),
                Some(Err(error)) => self.checkpoint_failed(&error),
                Some(Ok(())) | None => {}
            }
        }
        self.store_manifest();
    }

    /// The stem file's level since the last take. `None` while the stem has no file.
    pub fn take_level(&mut self, stem: Stem) -> Option<OutputLevel> {
        self.track_slot(stem).as_mut().map(StemTrack::take_level)
    }

    /// The stem's progress. Resets its recent peak.
    pub fn take_progress(&mut self, stem: Stem) -> Option<StemProgress> {
        let track = self.track_slot(stem).as_mut()?;
        let progress = track.progress();
        track.reset_recent_peak();
        Some(progress)
    }

    /// Writes all held audio, makes both files durable and marks the segment closed, with a
    /// second clock reading.
    ///
    /// # Errors
    ///
    /// Fails when `audio.json` cannot be stored. The files are complete by then; the segment
    /// stays `open` in the manifest, for repair at the next launch.
    pub fn finish(mut self) -> Result<SegmentReport, StemWriterError> {
        for stem in [Stem::Mic, Stem::Remote] {
            let outcome = self.track_slot(stem).as_mut().map(StemTrack::finish);
            self.collect_gaps(stem);
            if let Some(Err(error)) = outcome {
                self.stop_stem(stem, &error);
            }
        }
        let stems = [self.mic.as_ref(), self.remote.as_ref()]
            .into_iter()
            .flatten()
            .map(StemTrack::progress)
            .collect();
        let closing_clock = (self.read_clock)();
        let closing_utc = utc_timestamp(closing_clock.utc)?;
        let stem_records = self.stem_records();
        let closed_at = utc_timestamp(SystemTime::now())?;
        if let Some(segment) = self.segment_record_mut() {
            segment.stems = stem_records;
            segment.state = SegmentState::Closed;
            segment.closing_clock = Some(clock_record(closing_clock, closing_utc));
            segment.closed_at = Some(closed_at);
        }
        self.manifest.store(&self.folder)?;
        tracing::info!(segment.number = self.number, "segment.closed");
        Ok(SegmentReport {
            number: self.number,
            stems,
            events: std::mem::take(&mut self.events),
        })
    }
}
