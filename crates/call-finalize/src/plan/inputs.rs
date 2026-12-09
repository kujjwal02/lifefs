//! The video parts `video.json` lists, each with its first frame on its source's clock.

use std::path::Path;

use video_capture::{
    PartRecord, VideoManifest, VideoSegmentRecord, VideoSegmentState, VideoSource,
};

use super::{InputTrack, PartStart, SkipReason, SkippedInput, VideoPartInput};

/// Every placeable part of `video`, and an entry for each segment `call.mp4` does not fully
/// hold.
pub(super) fn video_parts(
    folder: &Path,
    video: &VideoManifest,
) -> (Vec<VideoPartInput>, Vec<SkippedInput>) {
    let mut skipped = Vec::new();
    let mut parts = Vec::new();
    for segment in &video.segments {
        if has_fragment_without_part(segment) {
            skipped.push(SkippedInput {
                segment: segment.number,
                track: InputTrack::Video,
                reason: SkipReason::NoPartRecord,
            });
        }
        match segment_parts(folder, segment) {
            Ok(SegmentParts {
                parts: segment_parts,
                is_any_without_clock,
            }) => {
                parts.extend(segment_parts);
                if is_any_without_clock {
                    skipped.push(SkippedInput {
                        segment: segment.number,
                        track: InputTrack::Video,
                        reason: SkipReason::NoClock,
                    });
                }
            }
            Err(reason) => skipped.push(SkippedInput {
                segment: segment.number,
                track: InputTrack::Video,
                reason,
            }),
        }
    }
    (parts, skipped)
}

/// How much longer than the logged playback latency the remote stem trails a Meet tab frame.
/// The tab capture spike measured the stem 99 and 113 ms (medians of two runs) behind the frame
/// it arrived with, against an `AudioContext` output latency of 41 to 45 ms; with Chrome's own tab
/// audio the same offset was 53 and 72 ms. The rest is capture and Meet's own audio and video
/// sync. Not yet measured on a real call.
const MEET_TAB_CALIBRATION_MS: f64 = 60.0;

/// A part's first frame on the clock its segment's source stamps.
fn part_start(segment: &VideoSegmentRecord, part: &PartRecord) -> Option<PartStart> {
    match segment.source {
        VideoSource::Window => Some(PartStart::HostTime {
            first_host_time_ns: part.first_host_time_ns?,
            own_clock: segment.clock,
        }),
        // A tab with no audio track logs no latency: nothing plays it back, so nothing trails.
        VideoSource::MeetTab => Some(PartStart::BrowserUtc {
            first_frame_at: part.first_frame_at?,
            remote_trail_ms: segment
                .playback_latency_ms
                .map_or(0.0, |latency_ms| latency_ms + MEET_TAB_CALIBRATION_MS),
        }),
    }
}

/// Whether a fragment names a part with no record. It never reaches `call.mp4`, so the skip
/// entry marks the segment as not fully held by `call.mp4`.
fn has_fragment_without_part(segment: &VideoSegmentRecord) -> bool {
    !segment.parts.is_empty()
        && segment.fragments.iter().any(|fragment| {
            !segment
                .parts
                .iter()
                .any(|part| part.number == fragment.part)
        })
}

/// The placeable parts of one segment.
struct SegmentParts {
    parts: Vec<VideoPartInput>,
    /// A part with fragments has no start on its source's clock. It stays out, and the skip
    /// entry marks the segment as not fully held by `call.mp4`.
    is_any_without_clock: bool,
}

/// The parts of one segment, from `lifefs-capture video` or the app's tab video writer.
fn segment_parts(folder: &Path, segment: &VideoSegmentRecord) -> Result<SegmentParts, SkipReason> {
    match segment.state {
        VideoSegmentState::Open => return Err(SkipReason::StillOpen),
        VideoSegmentState::Closed | VideoSegmentState::Recovered => {}
    }
    // A segment repair rebuilt from its files has no part records, so no host times.
    if segment.parts.is_empty() {
        return Err(if segment.fragments.is_empty() {
            SkipReason::Empty
        } else {
            SkipReason::NoClock
        });
    }
    let segment_dir = folder.join(&segment.folder);
    let mut parts = Vec::new();
    let mut is_any_without_clock = false;
    for part in &segment.parts {
        let fragments: Vec<_> = segment
            .fragments
            .iter()
            .filter(|fragment| fragment.part == part.number)
            .collect();
        if fragments.is_empty() {
            continue;
        }
        let Some(start) = part_start(segment, part) else {
            is_any_without_clock = true;
            continue;
        };
        parts.push(VideoPartInput {
            segment: segment.number,
            part: part.number,
            audio_segment: segment.audio_segment,
            start,
            init: segment_dir.join(&part.init),
            fragments: fragments
                .iter()
                .map(|fragment| segment_dir.join(&fragment.file))
                .collect(),
            length_ms: fragments.iter().map(|fragment| fragment.duration_ms).sum(),
            codec: part.codec,
            width_px: part.width_px,
            height_px: part.height_px,
        });
    }
    if parts.is_empty() && !is_any_without_clock {
        Err(SkipReason::Empty)
    } else {
        Ok(SegmentParts {
            parts,
            is_any_without_clock,
        })
    }
}
