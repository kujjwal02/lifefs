//! Which speaker a transcript line belongs to, from the call's speaker turns.
//!
//! The rule is mrec's `assign_segments`: the speaker whose turns cover the most of the span
//! wins, counted as the union of the overlaps so two overlapping turns of one speaker count
//! once. A tie goes to the lowest speaker number. A span no turn overlaps has no speaker: a
//! line in a silence is never given to the nearest stranger.

use std::collections::BTreeMap;

use lifefs_core::speaker::SpeakerTurn;

/// The speaker of the span `start_ms..end_ms`, in milliseconds from the capture's first sample.
/// `None` when no turn overlaps the span.
#[must_use]
pub fn speaker_for_span(turns: &[SpeakerTurn], start_ms: u32, end_ms: u32) -> Option<u8> {
    let mut overlaps_by_speaker: BTreeMap<u8, Vec<(u32, u32)>> = BTreeMap::new();
    for turn in turns {
        let overlap_start_ms = start_ms.max(turn.start_ms);
        let overlap_end_ms = end_ms.min(turn.end_ms);
        if overlap_end_ms > overlap_start_ms {
            overlaps_by_speaker
                .entry(turn.speaker)
                .or_default()
                .push((overlap_start_ms, overlap_end_ms));
        }
    }
    let mut best_speaker = None;
    let mut best_covered_ms = 0;
    // The map walks speakers in ascending order and only a longer cover replaces the best,
    // so a tie stays with the lowest speaker number.
    for (speaker, mut overlaps) in overlaps_by_speaker {
        let covered_ms = union_ms(&mut overlaps);
        if covered_ms > best_covered_ms {
            best_speaker = Some(speaker);
            best_covered_ms = covered_ms;
        }
    }
    best_speaker
}

/// The label of a remote line: the person's name when the owner or a voice match named the
/// speaker, else `Speaker N` with the separation's number counted from one. `None` when no turn
/// overlaps the line, so the caller keeps its own label.
#[must_use]
pub fn remote_line_label(
    turns: &[SpeakerTurn],
    display_names: &BTreeMap<u8, String>,
    start_ms: u32,
    end_ms: u32,
) -> Option<String> {
    let speaker = speaker_for_span(turns, start_ms, end_ms)?;
    Some(display_names.get(&speaker).map_or_else(
        || format!("Speaker {}", u16::from(speaker) + 1),
        Clone::clone,
    ))
}

fn union_ms(spans: &mut [(u32, u32)]) -> u32 {
    spans.sort_unstable();
    let mut total_ms = 0_u32;
    let mut covered_until_ms = 0;
    for &(start_ms, end_ms) in spans.iter() {
        total_ms = total_ms.saturating_add(end_ms.saturating_sub(start_ms.max(covered_until_ms)));
        covered_until_ms = covered_until_ms.max(end_ms);
    }
    total_ms
}
