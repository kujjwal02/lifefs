//! Moving both stems to the next segment when one reaches the 24-hour limit.

use std::time::SystemTime;

use stem_timing::Stem;

use super::{Segment, SegmentEvent};
use crate::manifest::{SegmentRecord, SegmentState};
use crate::track::StemTrack;
use crate::{clock_record, stem_file_name, utc_timestamp};

impl Segment {
    /// Ends both stems' files and continues them in the next segment. A stopped stem, or one
    /// whose next file cannot be created, stays listed in the closed segment and leaves the new
    /// one. One clock reading closes the old segment and opens the new one.
    pub(super) fn rotate(&mut self) {
        let from_number = self.number;
        let to_number = from_number + 1;
        self.end_stem_files();
        let clock = (self.read_clock)();
        let clock_utc = utc_timestamp(clock.utc).unwrap_or(self.clock_utc);
        let ended = self.stem_records();
        let closed_at = utc_timestamp(SystemTime::now()).ok();
        let mut next = None;
        if let Some(segment) = self.segment_record_mut() {
            segment.stems = ended;
            segment.state = SegmentState::Closed;
            segment.closing_clock = Some(clock_record(clock, clock_utc));
            segment.closed_at = closed_at;
            next = Some(SegmentRecord {
                number: to_number,
                call_id: segment.call_id.clone(),
                platform: segment.platform,
                state: SegmentState::Open,
                clock: Some(clock_record(clock, clock_utc)),
                closing_clock: None,
                closed_at: None,
                stems: Vec::new(),
                repair: None,
            });
        }
        self.manifest.segments.extend(next);
        self.number = to_number;
        self.clock = clock;
        self.clock_utc = clock_utc;
        self.start_stem_files(to_number);
        tracing::info!(
            segment.number = to_number,
            segment.previous_number = from_number,
            "segment.rotated"
        );
        self.events.push(SegmentEvent::Rotated {
            from_number,
            to_number,
        });
        self.store_manifest();
    }

    /// Ends the file of each stem that still writes. A stem whose file cannot be ended stops.
    pub(super) fn end_stem_files(&mut self) {
        for stem in [Stem::Mic, Stem::Remote] {
            let outcome = self
                .track_slot(stem)
                .as_mut()
                .filter(|track| !track.is_stopped())
                .map(StemTrack::end_file);
            self.collect_gaps(stem);
            if let Some(Err(error)) = outcome {
                self.stop_stem(stem, &error);
            }
        }
    }

    /// Opens each writing stem's file in segment `to_number`. A stopped stem, or one whose file
    /// cannot be created, leaves the segment.
    pub(super) fn start_stem_files(&mut self, to_number: u32) {
        for stem in [Stem::Mic, Stem::Remote] {
            let file = stem_file_name(to_number, stem);
            let path = self.folder.join(&file);
            let outcome = match self.track_slot(stem).as_mut() {
                None => continue,
                Some(track) if track.is_stopped() => None,
                Some(track) => Some(track.start_file(file, &path)),
            };
            if let Some(Err(error)) = &outcome {
                self.stop_stem(stem, error);
            }
            if !matches!(outcome, Some(Ok(()))) {
                *self.track_slot(stem) = None;
                self.retired.push(stem);
            }
        }
    }
}
