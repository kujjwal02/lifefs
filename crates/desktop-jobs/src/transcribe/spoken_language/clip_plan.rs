//! Which pieces of a call's speech the language check sends (decision 120). The check may send
//! up to 120 s per call, so the pieces spread over every window with speech and favour long
//! stretches of speech, which carry more words per second than short ones. Pure: the detector's
//! spans in, the pieces out.

use lifefs_stt::SpeechSpan;
use serde::{Deserialize, Serialize};
use stem_timing::Stem;

/// The audio the check may send for one call, silence between pieces included.
pub(super) const BUDGET_MS: u64 = 120_000;
/// More clip than this per window adds little: a window is one stretch of the call.
const MAX_WINDOW_CLIP_MS: u64 = 30_000;
/// Less clip than this per window yields too few words to judge it.
const MIN_WINDOW_CLIP_MS: u64 = 8_000;
/// A window with less speech than this on its two stems together is not checked.
pub(super) const MIN_WINDOW_SPEECH_MS: u64 = 6_000;
/// A stem with at least this much speech in a window gets at least this much of its clip, so
/// the owner's mic and the remote stem are both heard.
const MIN_STEM_CLIP_MS: u64 = 2_000;
/// Silence between two pieces, so no word spans two of them.
pub(super) const GAP_MS: u64 = 300;

/// The detector's speech in one stem of one window, in ms from the window's first sample.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct StemSpeech {
    pub window: u32,
    pub stem: Stem,
    pub spans: Vec<SpeechSpan>,
}

/// One piece of a stem window that the check sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ClipPiece {
    pub window: u32,
    pub stem: Stem,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// The windows the check judges and the pieces it sends, in call order.
pub(super) struct ClipPlan {
    /// Every window with enough speech to be judged, clipped or not.
    pub counted_windows: Vec<u32>,
    pub pieces: Vec<ClipPiece>,
}

/// The pieces for `speech`, the detector's spans of every stem window of the call.
pub(super) fn plan(speech: &[StemSpeech]) -> ClipPlan {
    let mut counted_windows: Vec<u32> = speech.iter().map(|stem| stem.window).collect();
    counted_windows.sort_unstable();
    counted_windows.dedup();
    counted_windows.retain(|window| window_speech_ms(speech, *window) >= MIN_WINDOW_SPEECH_MS);
    let clipped = clipped_windows(&counted_windows);
    let window_count = u64::try_from(clipped.len()).unwrap_or(u64::MAX).max(1);
    // Each piece is charged its gap in `stem_pieces`, so the pieces and gaps fit the budget.
    let clip_ms = (BUDGET_MS / window_count).min(MAX_WINDOW_CLIP_MS);
    let pieces = clipped
        .iter()
        .flat_map(|window| window_pieces(speech, *window, clip_ms))
        .collect();
    ClipPlan {
        counted_windows,
        pieces,
    }
}

/// The windows that get a clip: all of them while each gets `MIN_WINDOW_CLIP_MS`, else that
/// many spread evenly over the call.
fn clipped_windows(counted: &[u32]) -> Vec<u32> {
    let max_count = usize::try_from(BUDGET_MS / MIN_WINDOW_CLIP_MS).unwrap_or(usize::MAX);
    if counted.len() <= max_count {
        return counted.to_vec();
    }
    // The middle of each of `max_count` equal parts of the call.
    (0..max_count)
        .filter_map(|part| counted.get((2 * part + 1) * counted.len() / (2 * max_count)))
        .copied()
        .collect()
}

fn window_speech_ms(speech: &[StemSpeech], window: u32) -> u64 {
    speech
        .iter()
        .filter(|stem| stem.window == window)
        .map(|stem| spans_ms(&stem.spans))
        .sum()
}

fn spans_ms(spans: &[SpeechSpan]) -> u64 {
    spans
        .iter()
        .map(|span| span.end_ms.saturating_sub(span.start_ms))
        .sum()
}

/// The pieces of one window: `clip_ms` split between its stems by their share of its speech.
fn window_pieces(speech: &[StemSpeech], window: u32, clip_ms: u64) -> Vec<ClipPiece> {
    let stems: Vec<&StemSpeech> = speech.iter().filter(|stem| stem.window == window).collect();
    let total_ms = window_speech_ms(speech, window).max(1);
    let mut shares: Vec<u64> = stems
        .iter()
        .map(|stem| {
            let speech_ms = spans_ms(&stem.spans);
            let share_ms = clip_ms * speech_ms / total_ms;
            share_ms.max(MIN_STEM_CLIP_MS.min(speech_ms)).min(speech_ms)
        })
        .collect();
    // The floor can push the sum over the clip; the larger share gives the difference back.
    let over_ms = shares.iter().sum::<u64>().saturating_sub(clip_ms);
    if let Some(largest) = shares.iter_mut().max() {
        *largest = largest.saturating_sub(over_ms);
    }
    stems
        .iter()
        .zip(shares)
        .flat_map(|(stem, share_ms)| stem_pieces(stem, share_ms))
        .collect()
}

/// The longest spans of `stem` first, the last one trimmed, until `share_ms` is filled with
/// pieces and the gap after each; then back in time order.
fn stem_pieces(stem: &StemSpeech, share_ms: u64) -> Vec<ClipPiece> {
    let mut spans = stem.spans.clone();
    spans.sort_by_key(|span| std::cmp::Reverse(span.end_ms.saturating_sub(span.start_ms)));
    let mut left_ms = share_ms;
    let mut pieces = Vec::new();
    for span in spans {
        let length_ms = span
            .end_ms
            .saturating_sub(span.start_ms)
            .min(left_ms.saturating_sub(GAP_MS));
        if length_ms == 0 {
            break;
        }
        left_ms -= length_ms + GAP_MS;
        pieces.push(ClipPiece {
            window: stem.window,
            stem: stem.stem,
            start_ms: span.start_ms,
            end_ms: span.start_ms + length_ms,
        });
    }
    pieces.sort_by_key(|piece| piece.start_ms);
    pieces
}
