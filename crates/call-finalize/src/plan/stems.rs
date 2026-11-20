//! Stem audio on the timeline: chunks at their UTC start, then placed on the mix.

use std::collections::BTreeMap;

use stem_timing::Stem;
use stem_writer::{AudioManifest, SegmentState, StemRecord};

use super::clock::ClockReading;
use super::{MIX_RATE_HZ, SkipReason, SkippedInput, StemChunk};

/// Outside a run ahead, a stem's file and host time advance together, so a 1 s chunk at its own
/// host time places every sample in it.
const STEM_CHUNK_SAMPLES: u64 = MIX_RATE_HZ as u64;

/// Inside a run ahead, steering moves the file against host time by up to 1 ms per second. A
/// 10 ms chunk at its own host time then sits at most 10 us from where a 1 s one would leave
/// a 1 ms hole or a 1 ms double.
const STEERED_CHUNK_SAMPLES: u64 = MIX_RATE_HZ as u64 / 100;

/// A hole this short between two chunks of one stem is steering, not lost audio: the later
/// chunk starts that many samples earlier in its file instead, so the mix has no click. Real
/// losses are silence in the file itself.
const MAX_FILLED_HOLE_SAMPLES: u64 = MIX_RATE_HZ as u64 / 1000;

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// A chunk before the timeline start is known: its UTC start.
pub(super) struct UtcChunk {
    file_sample: u64,
    pub(super) utc_ns: i128,
    sample_count: u64,
}

/// A span of tab time, in UTC nanoseconds, whose remote stem audio trails the frames by
/// `trail_ns`.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "each field is in nanoseconds, and the unit belongs in its name"
)]
pub(super) struct TrailSpan {
    pub(super) start_ns: i128,
    pub(super) end_ns: i128,
    pub(super) trail_ns: i128,
}

/// Each audio segment's remote trail spans, by segment number.
pub(super) type RemoteTrails = BTreeMap<u32, Vec<TrailSpan>>;

/// Each closed or recovered stem's chunks in UTC nanoseconds.
pub(super) fn place_stems_in_utc<'a>(
    audio: &'a AudioManifest,
    audio_clocks: &BTreeMap<u32, ClockReading>,
    remote_trails_ns: &RemoteTrails,
    skipped: &mut Vec<SkippedInput>,
) -> Vec<(u32, &'a StemRecord, Vec<UtcChunk>)> {
    let mut utc_stems: Vec<(u32, &StemRecord, Vec<UtcChunk>)> = Vec::new();
    for segment in &audio.segments {
        for stem in &segment.stems {
            let mut skip = |reason| {
                skipped.push(SkippedInput {
                    segment: segment.number,
                    track: stem.stem.into(),
                    reason,
                });
            };
            match segment.state {
                SegmentState::Open => {
                    skip(SkipReason::StillOpen);
                    continue;
                }
                SegmentState::Closed | SegmentState::Recovered => {}
            }
            let Some(clock) = audio_clocks.get(&segment.number).copied() else {
                skip(SkipReason::NoClock);
                continue;
            };
            if stem.first_host_time_ns.is_none() || stem.samples_written == 0 {
                skip(SkipReason::Empty);
                continue;
            }
            let trail_spans: &[TrailSpan] = match stem.stem {
                Stem::Remote => remote_trails_ns
                    .get(&segment.number)
                    .map_or(&[], Vec::as_slice),
                Stem::Mic => &[],
            };
            let chunks = utc_chunks(stem, clock, trail_spans);
            utc_stems.push((segment.number, stem, chunks));
        }
    }
    utc_stems
}

/// Places a stem's chunks on the mix, in file order. Where a run ahead starts, the file holds
/// audio twice for one span of host time: the later copy loses its head, so nothing plays
/// doubled. A steering hole too short to be a loss is filled from the file.
pub(super) fn mix_chunks(chunks: &[UtcChunk], origin_ns: i128) -> Vec<StemChunk> {
    let mut placed: Vec<StemChunk> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        let mut mix_chunk = StemChunk {
            file_sample: chunk.file_sample,
            mix_sample: ns_to_mix_samples(chunk.utc_ns - origin_ns),
            sample_count: chunk.sample_count,
        };
        if let Some(last) = placed.last() {
            let last_end = last.mix_sample + last.sample_count;
            if mix_chunk.mix_sample < last_end {
                let overlap = last_end - mix_chunk.mix_sample;
                if overlap >= mix_chunk.sample_count {
                    continue;
                }
                mix_chunk.file_sample += overlap;
                mix_chunk.mix_sample = last_end;
                mix_chunk.sample_count -= overlap;
            } else {
                let hole = mix_chunk.mix_sample - last_end;
                if hole <= MAX_FILLED_HOLE_SAMPLES && hole <= mix_chunk.file_sample {
                    mix_chunk.file_sample -= hole;
                    mix_chunk.mix_sample = last_end;
                    mix_chunk.sample_count += hole;
                }
            }
        }
        placed.push(mix_chunk);
    }
    placed
}

/// The file's runs ahead as sample spans, and the samples where the file jumps against host
/// time: each run's start and end, and the file's end, in order.
fn steered_spans(stem: &StemRecord) -> (Vec<(u64, u64)>, Vec<u64>) {
    let to_sample = |ms: f64| -> u64 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to the file's sample range first"
        )]
        let sample = (ms.max(0.0) * f64::from(MIX_RATE_HZ) / 1e3).round() as u64;
        sample.min(stem.samples_written)
    };
    let steered: Vec<(u64, u64)> = stem
        .runs_ahead
        .iter()
        .map(|span| {
            let end = span.end_ms.map_or(stem.samples_written, to_sample);
            (to_sample(span.start_ms), end)
        })
        .collect();
    let mut cuts: Vec<u64> = steered
        .iter()
        .flat_map(|(start, end)| [*start, *end])
        .chain([stem.samples_written])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    (steered, cuts)
}

/// Cuts the stem into chunks, each at the UTC of its own first sample: 1 s chunks where file
/// and host time move together, 10 ms ones inside a run ahead. Cuts fall on each run's start
/// and end, where the file jumps against host time. A chunk heard inside a trail span moves
/// earlier by that span's trail; a 1 s chunk across a span's edge moves whole or not at all.
fn utc_chunks(stem: &StemRecord, clock: ClockReading, trail_spans: &[TrailSpan]) -> Vec<UtcChunk> {
    let (steered, cuts) = steered_spans(stem);
    let mut chunks = Vec::new();
    let mut file_sample = 0_u64;
    while file_sample < stem.samples_written {
        let next_cut = cuts
            .iter()
            .copied()
            .find(|cut| *cut > file_sample)
            .unwrap_or(stem.samples_written);
        let is_steered = steered
            .iter()
            .any(|(start, end)| (*start..*end).contains(&file_sample));
        let chunk_length = if is_steered {
            STEERED_CHUNK_SAMPLES
        } else {
            STEM_CHUNK_SAMPLES
        };
        let sample_count = chunk_length.min(next_cut - file_sample);
        #[expect(
            clippy::cast_precision_loss,
            reason = "sample counts stay far below 2^52"
        )]
        let file_ms = file_sample as f64 * 1e3 / f64::from(MIX_RATE_HZ);
        if let Some(host_time_ns) = stem.host_time_at(file_ms) {
            let heard_ns = clock.utc_ns_at(host_time_ns);
            let trail_ns = trail_spans
                .iter()
                .find(|span| (span.start_ns..span.end_ns).contains(&(heard_ns - span.trail_ns)))
                .map_or(0, |span| span.trail_ns);
            chunks.push(UtcChunk {
                file_sample,
                utc_ns: heard_ns - trail_ns,
                sample_count,
            });
        }
        file_sample += sample_count;
    }
    chunks
}

/// The mix sample nearest a timeline position.
fn ns_to_mix_samples(ns: i128) -> u64 {
    let rate = i128::from(MIX_RATE_HZ);
    let samples = (ns.max(0) * rate + NANOS_PER_SECOND / 2) / NANOS_PER_SECOND;
    u64::try_from(samples).unwrap_or(u64::MAX)
}
