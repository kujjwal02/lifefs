//! The speaker of each remote speech word, from the call's speaker turns. A turn counts
//! milliseconds from the capture's first sample and a word counts seconds from the
//! transcript's start, so each word is moved onto the capture's clock before the turns are
//! asked. A word of no length overlaps no turn and joins the line before it.

use std::collections::BTreeMap;

use jiff::Timestamp;
use lifefs_core::SpeakerTurn;

/// The speaker turns of the call's newest diarization, and the moment their clock starts: the
/// first sample of the call's first capture.
pub(crate) struct CallTurns {
    pub capture_started_at: Timestamp,
    pub turns: Vec<SpeakerTurn>,
}

/// The turns with the starts of the two clocks.
pub(super) struct TurnClock<'turns> {
    transcript_started_at: Timestamp,
    capture_started_at: Timestamp,
    turns: &'turns [SpeakerTurn],
}

impl CallTurns {
    pub(super) fn on_clock(&self, transcript_started_at: Timestamp) -> TurnClock<'_> {
        TurnClock {
            transcript_started_at,
            capture_started_at: self.capture_started_at,
            turns: &self.turns,
        }
    }
}

impl TurnClock<'_> {
    /// The speaker whose turns overlap `word_start_s..word_end_s` on the transcript's clock most,
    /// counted as the union of the overlaps, so two overlapping turns of one speaker count once.
    /// A tie goes to the lowest speaker number. This is the speakers pipeline's line rule
    /// (`lifefs_speakers::align`), which keeps it private. `None` when no turn overlaps: a word
    /// in a silence is never given to the nearest speaker.
    pub(super) fn speaker(&self, word_start_s: f64, word_end_s: f64) -> Option<u8> {
        let from_ms = capture_ms(
            self.transcript_started_at,
            self.capture_started_at,
            word_start_s,
        );
        let to_ms = capture_ms(
            self.transcript_started_at,
            self.capture_started_at,
            word_end_s,
        );
        let mut overlaps_by_speaker: BTreeMap<u8, Vec<(u32, u32)>> = BTreeMap::new();
        for turn in self.turns {
            let overlap_from_ms = from_ms.max(turn.start_ms);
            let overlap_to_ms = to_ms.min(turn.end_ms);
            if overlap_to_ms > overlap_from_ms {
                overlaps_by_speaker
                    .entry(turn.speaker)
                    .or_default()
                    .push((overlap_from_ms, overlap_to_ms));
            }
        }
        // The map walks speakers in ascending order and only a longer cover replaces the best,
        // so a tie stays with the lowest number.
        let mut best: Option<(u8, u32)> = None;
        for (speaker, mut overlaps) in overlaps_by_speaker {
            let covered_ms = union_ms(&mut overlaps);
            match best {
                Some((_, best_ms)) if best_ms >= covered_ms => {}
                Some(_) | None => best = Some((speaker, covered_ms)),
            }
        }
        best.map(|(speaker, _)| speaker)
    }
}

/// A transcript second as milliseconds from the capture's first sample: the one conversion the
/// merge and the labels step both use. A moment before the capture started is zero.
pub(crate) fn capture_ms(
    transcript_started_at: Timestamp,
    capture_started_at: Timestamp,
    second: f64,
) -> u32 {
    let transcript_offset_ms = transcript_started_at
        .duration_since(capture_started_at)
        .as_millis();
    let line_ms = jiff::SignedDuration::from_secs_f64(second.max(0.0)).as_millis();
    u32::try_from((transcript_offset_ms + line_ms).max(0)).unwrap_or(u32::MAX)
}

/// The milliseconds `spans` cover, each moment once.
fn union_ms(spans: &mut [(u32, u32)]) -> u32 {
    spans.sort_unstable();
    let mut total_ms = 0_u32;
    let mut covered_until_ms = 0;
    for &(from_ms, to_ms) in spans.iter() {
        total_ms = total_ms.saturating_add(to_ms.saturating_sub(from_ms.max(covered_until_ms)));
        covered_until_ms = covered_until_ms.max(to_ms);
    }
    total_ms
}
