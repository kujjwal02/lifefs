//! The check every proposed mute passes before it changes a transcript. It checks structure,
//! provenance and timing, not wording: the model is the only judge of what repeats what. From
//! mrec `pi/src/duplicates.rs` (`validate_duplicates`).

use std::collections::{BTreeMap, BTreeSet};

use super::{DuplicateMicSpan, EchoFailure, EchoLine, Track};

/// A cited remote line must lie within this of the mic line it explains.
pub(super) const NEARBY_MS: u64 = 5_000;
/// A decision cites at most this many remote lines.
const MAX_CITED_LINES: usize = 16;
const MAX_LINES: usize = 200_000;
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 65_536;
const MAX_CALL_MS: u64 = 6 * 3_600_000;

/// The lines by seq.
///
/// # Errors
/// [`EchoFailure::TooLarge`] past the size caps; [`EchoFailure::InvalidProposal`] for an empty
/// span or repeated seq.
pub(super) fn index(lines: &[EchoLine]) -> Result<BTreeMap<u32, &EchoLine>, EchoFailure> {
    if lines.len() > MAX_LINES {
        return Err(EchoFailure::TooLarge);
    }
    let mut text_bytes = 0_usize;
    let mut by_seq = BTreeMap::new();
    for line in lines {
        text_bytes = text_bytes.saturating_add(line.text.len());
        if text_bytes > MAX_TEXT_BYTES || line.text.len() > MAX_LINE_BYTES {
            return Err(EchoFailure::TooLarge);
        }
        if line.end_ms > MAX_CALL_MS {
            return Err(EchoFailure::TooLarge);
        }
        if line.start_ms >= line.end_ms || by_seq.insert(line.seq, line).is_some() {
            return Err(EchoFailure::InvalidProposal);
        }
    }
    Ok(by_seq)
}

/// Whether every decision mutes one whole mic line, once, citing 1 to 16 remote lines within
/// 5 s of it, and no muted span overlaps a mic line that stays.
///
/// # Errors
/// [`EchoFailure::InvalidProposal`] when any decision breaks a rule; no decision is then used.
pub(super) fn validate(
    decisions: &[DuplicateMicSpan],
    lines: &[EchoLine],
) -> Result<(), EchoFailure> {
    validate_for_targets(decisions, lines, None)
}

pub(super) fn validate_chunk(
    decisions: &[DuplicateMicSpan],
    lines: &[EchoLine],
    target_seqs: &[u32],
) -> Result<(), EchoFailure> {
    validate_for_targets(decisions, lines, Some(target_seqs))
}

fn validate_for_targets(
    decisions: &[DuplicateMicSpan],
    lines: &[EchoLine],
    target_seqs: Option<&[u32]>,
) -> Result<(), EchoFailure> {
    let by_seq = index(lines)?;
    if decisions.len() > lines.len() {
        return Err(EchoFailure::InvalidProposal);
    }
    let mut muted_seqs = BTreeSet::new();
    for decision in decisions {
        let mic = by_seq
            .get(&decision.mic_seq)
            .ok_or(EchoFailure::InvalidProposal)?;
        let is_whole_mic_line = mic.track == Track::Mic
            && decision.start_ms == mic.start_ms
            && decision.end_ms == mic.end_ms;
        if !is_whole_mic_line
            || !muted_seqs.insert(mic.seq)
            || decision.system_seqs.is_empty()
            || decision.system_seqs.len() > MAX_CITED_LINES
        {
            return Err(EchoFailure::InvalidProposal);
        }
        cites_nearby_remote_lines(decision, mic, &by_seq)?;
    }
    spares_kept_mic_lines(decisions, lines, &muted_seqs, target_seqs)
}

fn cites_nearby_remote_lines(
    decision: &DuplicateMicSpan,
    mic: &EchoLine,
    by_seq: &BTreeMap<u32, &EchoLine>,
) -> Result<(), EchoFailure> {
    let mut cited = BTreeSet::new();
    for seq in &decision.system_seqs {
        let system = by_seq.get(seq).ok_or(EchoFailure::InvalidProposal)?;
        if system.track != Track::System
            || !cited.insert(*seq)
            || mic.start_ms >= system.end_ms.saturating_add(NEARBY_MS)
            || system.start_ms >= mic.end_ms.saturating_add(NEARBY_MS)
        {
            return Err(EchoFailure::InvalidProposal);
        }
    }
    Ok(())
}

/// Refuses a mute that would silence a mic line that stays and overlaps it. Sorted spans keep
/// the check bounded on a hostile transcript: no all-pairs comparison.
fn spares_kept_mic_lines(
    decisions: &[DuplicateMicSpan],
    lines: &[EchoLine],
    muted_seqs: &BTreeSet<u32>,
    target_seqs: Option<&[u32]>,
) -> Result<(), EchoFailure> {
    let mut muted_spans: Vec<(u64, u64)> = decisions
        .iter()
        .map(|decision| (decision.start_ms, decision.end_ms))
        .collect();
    muted_spans.sort_unstable();
    let mut furthest_end_ms = 0;
    let latest_ends_ms: Vec<u64> = muted_spans
        .iter()
        .map(|span| {
            furthest_end_ms = furthest_end_ms.max(span.1);
            furthest_end_ms
        })
        .collect();
    for line in lines.iter().filter(|line| {
        line.track == Track::Mic
            && !muted_seqs.contains(&line.seq)
            && target_seqs.is_none_or(|targets| targets.contains(&line.seq))
    }) {
        // The lines' order is not trusted, so each kept line searches the sorted spans.
        let starting_before_line_end = muted_spans.partition_point(|span| span.0 < line.end_ms);
        let overlaps_muted_span = starting_before_line_end
            .checked_sub(1)
            .and_then(|last| latest_ends_ms.get(last))
            .is_some_and(|end_ms| *end_ms > line.start_ms);
        if overlaps_muted_span {
            return Err(EchoFailure::InvalidProposal);
        }
    }
    Ok(())
}
