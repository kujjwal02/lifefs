//! Track access and the segment's `audio.json` entry: gaps, stopped stems and checkpoints.

use jiff::{SignedDuration, Timestamp};
use stem_timing::Stem;

use super::{Segment, SegmentEvent};
use crate::StemWriterError;
use crate::manifest::{SegmentRecord, StemRecord};
use crate::track::StemTrack;

impl Segment {
    /// The stem's track when it takes writes; `None` when it stopped.
    pub(super) fn writable_track(
        &mut self,
        stem: Stem,
    ) -> Result<Option<&mut StemTrack>, StemWriterError> {
        let number = self.number;
        let is_retired = self.retired.contains(&stem);
        match self.track_slot(stem).as_mut() {
            Some(track) if track.is_stopped() => Ok(None),
            Some(track) => Ok(Some(track)),
            None if is_retired => Ok(None),
            None => Err(StemWriterError::StemMissing { stem, number }),
        }
    }

    /// The stem's track while it still takes writes.
    pub(super) fn writing_track(&self, stem: Stem) -> Option<&StemTrack> {
        let slot = match stem {
            Stem::Mic => self.mic.as_ref(),
            Stem::Remote => self.remote.as_ref(),
        };
        slot.filter(|track| !track.is_stopped())
    }

    pub(super) fn collect_gaps(&mut self, stem: Stem) {
        let gaps = self
            .track_slot(stem)
            .as_mut()
            .map(StemTrack::take_new_gaps)
            .unwrap_or_default();
        self.events
            .extend(gaps.into_iter().map(|gap| SegmentEvent::Gap { stem, gap }));
    }

    pub(super) fn stop_stem(&mut self, stem: Stem, error: &StemWriterError) {
        let reason = error.to_string();
        tracing::error!(
            capture.stem = %stem,
            exception.message = %reason,
            segment.number = self.number,
            "stem.stopped"
        );
        if let Some(track) = self.track_slot(stem).as_mut() {
            stop_track(track, stem, reason.clone());
        }
        self.events.push(SegmentEvent::StemStopped { stem, reason });
    }

    pub(super) fn checkpoint_failed(&mut self, error: &StemWriterError) {
        let reason = error.to_string();
        tracing::warn!(exception.message = %reason, segment.number = self.number, "segment.checkpoint_failed");
        self.events.push(SegmentEvent::CheckpointFailed { reason });
    }

    /// Stores the manifest. A failure is logged and becomes an event; the next checkpoint
    /// stores it again.
    pub(super) fn store_manifest(&mut self) {
        let stems = self.stem_records();
        if let Some(segment) = self.segment_record_mut() {
            segment.stems = stems;
        }
        if let Err(error) = self.manifest.store(&self.folder) {
            self.checkpoint_failed(&error);
        }
    }

    pub(super) fn stem_records(&self) -> Vec<StemRecord> {
        [self.mic.as_ref(), self.remote.as_ref()]
            .into_iter()
            .flatten()
            .map(|track| {
                let started_at = track.first_host_time_ns().and_then(|ns| self.utc_at(ns));
                track.record(started_at)
            })
            .collect()
    }

    /// UTC of a host time, through the segment's clock reading.
    pub(super) fn utc_at(&self, host_time_ns: u64) -> Option<Timestamp> {
        let offset_ns = i128::from(host_time_ns) - i128::from(self.clock.host_time_ns);
        let offset = SignedDuration::from_nanos(i64::try_from(offset_ns).ok()?);
        self.clock_utc.checked_add(offset).ok()
    }

    pub(super) fn segment_record_mut(&mut self) -> Option<&mut SegmentRecord> {
        let number = self.number;
        self.manifest
            .segments
            .iter_mut()
            .rev()
            .find(|segment| segment.number == number)
    }

    pub(super) fn track_slot(&mut self, stem: Stem) -> &mut Option<StemTrack> {
        match stem {
            Stem::Mic => &mut self.mic,
            Stem::Remote => &mut self.remote,
        }
    }
}

fn stop_track(track: &mut StemTrack, stem: Stem, reason: String) {
    track.stop(reason);
    // Best effort: keep what the file already holds playable.
    if let Err(sync_error) = track.sync() {
        tracing::warn!(capture.stem = %stem, exception.message = %sync_error, "stem.sync_failed");
    }
}
