//! Where each recorded piece of a call sits on the one timeline `call.mp4` plays on. Portable: it
//! reads `audio.json` and `video.json` and opens no media.
//!
//! The timeline is UTC, from the earliest piece. Inside a segment pair the offset between video
//! and stems is a host time difference: a window capture part starts at its first frame's host
//! time, read through the paired audio segment's clock reading, the same reading that places the
//! stems. Segments that do not pair, and separate pairs, sit apart by their own clock readings,
//! since host time stands still while the Mac sleeps. A Meet tab part starts at the UTC Chrome
//! stamped on its first frame, and its paired remote stem moves earlier by the tab audio's
//! playback latency.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub use crate::outcome::{InputTrack, SkipReason, SkippedInput};
use jiff::Timestamp;
use stem_timing::Stem;
use stem_writer::AudioManifest;
use video_capture::{ClockRecord, VideoCodec, VideoManifest};

use self::clock::{ClockReading, ClockRuns};
use self::stems::{RemoteTrails, TrailSpan, mix_chunks, place_stems_in_utc};
use crate::FinalizeError;

mod clock;
mod inputs;
mod stems;

/// The mix keeps the stems' rate: resampling up would add bytes and no speech.
pub const MIX_RATE_HZ: u32 = stem_writer::OUTPUT_RATE_HZ;

/// When a video part's first frame was captured: the input finalize places each part by.
#[derive(Debug, Clone, Copy)]
pub enum PartStart {
    /// Window capture: frames carry the host clock the stems use. `own_clock` is the video
    /// segment's reading, used only when no audio segment pairs with it.
    HostTime {
        first_host_time_ns: u64,
        own_clock: Option<ClockRecord>,
    },
    /// Meet tab capture: Chrome stamps each frame with UTC as it arrives. The remote stem hears
    /// the tab `remote_trail_ms` later: the playback latency the lifefs extension logs at capture plus a fixed
    /// calibration. The paired remote stem moves that much earlier over the part's span.
    BrowserUtc {
        first_frame_at: Timestamp,
        remote_trail_ms: f64,
    },
}

/// One run of video fragments that share an init segment.
#[derive(Debug, Clone)]
pub struct VideoPartInput {
    pub segment: u32,
    pub part: u32,
    /// The audio segment recorded beside it.
    pub audio_segment: Option<u32>,
    pub start: PartStart,
    pub init: PathBuf,
    pub fragments: Vec<PathBuf>,
    pub length_ms: f64,
    pub codec: VideoCodec,
    pub width_px: u32,
    pub height_px: u32,
}

/// A video part at its place on the timeline.
#[derive(Debug, Clone)]
pub struct PlacedPart {
    pub segment: u32,
    pub part: u32,
    pub init: PathBuf,
    pub fragments: Vec<PathBuf>,
    /// Where its first frame plays, from the timeline start.
    pub start_ns: u64,
    pub length_ns: u64,
    pub codec: VideoCodec,
    pub width_px: u32,
    pub height_px: u32,
}

/// A run of stem samples that sits at one place on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StemChunk {
    pub file_sample: u64,
    pub mix_sample: u64,
    pub sample_count: u64,
}

#[derive(Debug, Clone)]
pub struct PlacedStem {
    pub segment: u32,
    pub stem: Stem,
    pub file: PathBuf,
    /// In file order.
    pub chunks: Vec<StemChunk>,
}

#[derive(Debug, Clone)]
pub struct CallTimeline {
    /// UTC at the timeline's start: the earliest frame or sample.
    pub started_at: Option<Timestamp>,
    pub length_ns: u64,
    /// By start.
    pub parts: Vec<PlacedPart>,
    pub stems: Vec<PlacedStem>,
    pub skipped: Vec<SkippedInput>,
}

/// Reads both manifests of a call folder and places every closed or recovered segment.
///
/// # Errors
///
/// Fails when a manifest is unreadable or from a newer schema.
pub fn plan_folder(folder: &Path) -> Result<CallTimeline, FinalizeError> {
    let audio = if folder.join(stem_writer::MANIFEST_FILE_NAME).exists() {
        AudioManifest::load(folder)?
    } else {
        AudioManifest {
            schema_version: stem_writer::MANIFEST_SCHEMA_VERSION,
            segments: Vec::new(),
        }
    };
    let video = VideoManifest::load_or_new(folder)?;
    let (parts, skipped) = inputs::video_parts(folder, &video);
    let mut timeline = plan(folder, &audio, &parts);
    timeline.skipped.splice(0..0, skipped);
    Ok(timeline)
}

/// Places the parts and every closed or recovered stem of `audio`.
#[must_use]
pub fn plan(folder: &Path, audio: &AudioManifest, parts: &[VideoPartInput]) -> CallTimeline {
    let mut skipped = Vec::new();
    let mut clock_runs = ClockRuns::default();
    let audio_clocks = clock::audio_clocks(audio, &mut clock_runs);

    let (part_starts, remote_trails_ns) =
        start_parts(parts, &audio_clocks, &mut clock_runs, &mut skipped);
    let utc_stems = place_stems_in_utc(audio, &audio_clocks, &remote_trails_ns, &mut skipped);

    let origin_ns = part_starts
        .iter()
        .map(|(_, start)| *start)
        .chain(
            utc_stems
                .iter()
                .filter_map(|(_, _, chunks)| chunks.first().map(|chunk| chunk.utc_ns)),
        )
        .min();
    let Some(origin_ns) = origin_ns else {
        return CallTimeline {
            started_at: None,
            length_ns: 0,
            parts: Vec::new(),
            stems: Vec::new(),
            skipped,
        };
    };

    let (placed_parts, mut length_ns) = place_parts(part_starts, origin_ns);

    let stems = utc_stems
        .into_iter()
        .map(|(segment, stem, chunks)| {
            let chunks = mix_chunks(&chunks, origin_ns);
            if let Some(last) = chunks.last() {
                length_ns = length_ns.max(mix_samples_to_ns(last.mix_sample + last.sample_count));
            }
            PlacedStem {
                segment,
                stem: stem.stem,
                file: folder.join(&stem.file),
                chunks,
            }
        })
        .collect();

    CallTimeline {
        started_at: Timestamp::from_nanosecond(origin_ns).ok(),
        length_ns,
        parts: placed_parts,
        stems,
        skipped,
    }
}

/// The parts at their places from `origin_ns`, by start, and where the last of them ends.
fn place_parts(
    part_starts: Vec<(&VideoPartInput, i128)>,
    origin_ns: i128,
) -> (Vec<PlacedPart>, u64) {
    let mut length_ns = 0_u64;
    let mut placed_parts: Vec<PlacedPart> = part_starts
        .into_iter()
        .map(|(part, start_utc_ns)| {
            let start_ns = nonnegative_ns(start_utc_ns - origin_ns);
            let part_length_ns = nonnegative_ns(ms_to_ns(part.length_ms));
            length_ns = length_ns.max(start_ns + part_length_ns);
            PlacedPart {
                segment: part.segment,
                part: part.part,
                init: part.init.clone(),
                fragments: part.fragments.clone(),
                start_ns,
                length_ns: part_length_ns,
                codec: part.codec,
                width_px: part.width_px,
                height_px: part.height_px,
            }
        })
        .collect();
    placed_parts.sort_by_key(|part| part.start_ns);
    (placed_parts, length_ns)
}

/// Each part's first frame in UTC nanoseconds, and each audio segment's remote trail spans from
/// its browser parts.
fn start_parts<'a>(
    parts: &'a [VideoPartInput],
    audio_clocks: &BTreeMap<u32, ClockReading>,
    clock_runs: &mut ClockRuns,
    skipped: &mut Vec<SkippedInput>,
) -> (Vec<(&'a VideoPartInput, i128)>, RemoteTrails) {
    // Audio outside every browser part's span played through nothing the lifefs extension controls, so it
    // keeps its place.
    let mut remote_trails_ns = RemoteTrails::new();
    let mut part_starts: Vec<(&VideoPartInput, i128)> = Vec::new();
    for part in parts {
        let start_utc_ns = match part.start {
            PartStart::HostTime {
                first_host_time_ns,
                own_clock,
            } => {
                let paired = part
                    .audio_segment
                    .and_then(|number| audio_clocks.get(&number).copied());
                let own = own_clock.map(|clock| clock_runs.run_reading(clock.into()));
                let Some(clock) = paired.or(own) else {
                    skipped.push(SkippedInput {
                        segment: part.segment,
                        track: InputTrack::Video,
                        reason: SkipReason::NoClock,
                    });
                    continue;
                };
                clock.utc_ns_at(first_host_time_ns)
            }
            PartStart::BrowserUtc {
                first_frame_at,
                remote_trail_ms,
            } => {
                let start_ns = first_frame_at.as_nanosecond();
                if let Some(number) = part.audio_segment {
                    remote_trails_ns.entry(number).or_default().push(TrailSpan {
                        start_ns,
                        end_ns: start_ns + ms_to_ns(part.length_ms),
                        trail_ns: ms_to_ns(remote_trail_ms),
                    });
                }
                start_ns
            }
        };
        part_starts.push((part, start_utc_ns));
    }

    (part_starts, remote_trails_ns)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "latencies are milliseconds, far inside i128 nanoseconds"
)]
fn ms_to_ns(ms: f64) -> i128 {
    (ms * 1e6).round() as i128
}

fn nonnegative_ns(ns: i128) -> u64 {
    u64::try_from(ns.max(0)).unwrap_or(u64::MAX)
}

#[must_use]
pub fn mix_samples_to_ns(samples: u64) -> u64 {
    let ns = u128::from(samples) * 1_000_000_000 / u128::from(MIX_RATE_HZ);
    u64::try_from(ns).unwrap_or(u64::MAX)
}
