//! Which speaker a stretch of remote speech belongs to, from the speaker turns of its capture.
//!
//! The rule is mrec's `assign_segments`: the speaker whose turns cover the most of the span
//! wins, counted as the union of the overlaps so two overlapping turns of one speaker count
//! once. A tie goes to the lowest speaker number. A span no turn overlaps has no speaker: a
//! line in a silence is never given to the nearest stranger.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallId, ObservationId};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::diarization::CallDiarizations;
use crate::voiceprint::same_voice_in;
use crate::{diarization, merge, speakers};

/// The speaker of the span `start_ms..end_ms`, in milliseconds from the capture's first sample.
/// `None` when no turn overlaps the span.
fn speaker_for_span(turns: &[CallTurn], start_ms: u32, end_ms: u32) -> Option<RemoteSpeaker> {
    let mut overlaps_by_speaker: BTreeMap<RemoteSpeaker, Vec<(u32, u32)>> = BTreeMap::new();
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
    // so a tie stays with the lowest speaker.
    for (speaker, mut overlaps) in overlaps_by_speaker {
        let covered_ms = union_ms(&mut overlaps);
        if covered_ms > best_covered_ms {
            best_speaker = Some(speaker);
            best_covered_ms = covered_ms;
        }
    }
    best_speaker
}

/// How long `speaker` spoke, in milliseconds: the union of its turns, so two overlapping turns
/// count once.
#[must_use]
pub(crate) fn spoken_ms(turns: &[SpeakerTurn], speaker: u8) -> u32 {
    let mut spans: Vec<(u32, u32)> = turns
        .iter()
        .filter(|turn| turn.speaker == speaker && turn.end_ms > turn.start_ms)
        .map(|turn| (turn.start_ms, turn.end_ms))
        .collect();
    union_ms(&mut spans)
}

/// How long each speaker of the call spoke, in milliseconds, over every capture, with merged
/// speakers counted in the speaker they were merged into. A speaker of another capture that no
/// voice of the naming line matches is left out. Empty when the call has no diarization.
///
/// # Errors
/// As [`CallSpeakers::for_call`].
pub async fn spoken_ms_by_speaker(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<BTreeMap<u8, u32>, SpeakersError> {
    let speakers = match CallSpeakers::for_call(pool, CallId::from_uuid(call_id)).await? {
        SpeakersOfCall::Numbered(speakers) => speakers,
        SpeakersOfCall::PinnedLineGone(_) | SpeakersOfCall::NoNumbering => {
            return Ok(BTreeMap::new());
        }
    };
    let mut spoken: BTreeMap<u8, u32> = BTreeMap::new();
    for capture in &speakers.captures {
        let numbers: BTreeSet<u8> = capture
            .turns
            .iter()
            .filter_map(|turn| turn.speaker.call_number())
            .collect();
        for number in numbers {
            let mut spans: Vec<(u32, u32)> = capture
                .turns
                .iter()
                .filter(|turn| turn.speaker == RemoteSpeaker::OfCall(number))
                .map(|turn| (turn.start_ms, turn.end_ms))
                .collect();
            let total = spoken.entry(number).or_default();
            *total = total.saturating_add(union_ms(&mut spans));
        }
    }
    Ok(spoken)
}

/// Who spoke a stretch of remote audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RemoteSpeaker {
    /// A speaker of the call, by the number its speaker rows use: the naming line's number,
    /// with a merged speaker folded into the speaker it was merged into.
    OfCall(u8),
    /// A speaker of another capture whose voice matches no speaker of the naming line, by that
    /// capture's own number. Nobody can name it, and its number names no speaker row.
    Unmatched(u8),
}

impl RemoteSpeaker {
    /// The number the call's speaker rows use. `None` for an unmatched speaker.
    #[must_use]
    pub const fn call_number(self) -> Option<u8> {
        match self {
            Self::OfCall(number) => Some(number),
            Self::Unmatched(_) => None,
        }
    }
}

/// One turn with its speaker as the call knows it.
#[derive(Clone, PartialEq, Eq)]
struct CallTurn {
    speaker: RemoteSpeaker,
    start_ms: u32,
    end_ms: u32,
}

/// One capture's turns, on the capture's own clock.
#[derive(Clone, PartialEq, Eq)]
struct CaptureTurns {
    capture_started_at: Option<Timestamp>,
    clock_started_at: Timestamp,
    turns: Vec<CallTurn>,
}

/// Who spoke each stretch of a call's remote audio, capture by capture, and the names of the
/// speakers tied to a person. Each capture's line numbers its speakers apart; the naming line's
/// numbers are the call's, and another capture's speaker takes the naming line's number its
/// voice matches. A line with no vectors, such as one stripped after a forget (decision 89),
/// matches nobody. `Debug` prints counts only.
#[derive(Clone, PartialEq, Eq)]
pub struct CallSpeakers {
    captures: Vec<CaptureTurns>,
    display_names: BTreeMap<u8, String>,
}

// Hand-written so a `?speakers` in a log never prints a name.
impl std::fmt::Debug for CallSpeakers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CallSpeakers")
            .field("captures", &self.captures.len())
            .field("named_speakers", &self.display_names.len())
            .finish()
    }
}

/// The speakers of a call, or why it has none. With no numbering the caller keeps its own labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeakersOfCall {
    Numbered(CallSpeakers),
    /// The call is pinned and a call book write moved its pinned line to another call
    /// (decision 98). Its confirmed speakers have no numbers until a person decides.
    PinnedLineGone(ObservationId),
    /// No diarization line yet, or no `capture_started` line to set the turns' clock.
    NoNumbering,
}

impl CallSpeakers {
    /// The speakers of `call`.
    ///
    /// # Errors
    /// As [`diarization::of_call`], [`merge::canonical_speakers`] and
    /// [`speakers::display_names`].
    pub async fn for_call(pool: &PgPool, call: CallId) -> Result<SpeakersOfCall, SpeakersError> {
        let (naming, others) = match diarization::of_call(pool, call).await? {
            CallDiarizations::Numbered { naming, others } => (naming, others),
            CallDiarizations::PinnedLineGone(pinned) => {
                return Ok(SpeakersOfCall::PinnedLineGone(pinned));
            }
            CallDiarizations::NoNumbering => return Ok(SpeakersOfCall::NoNumbering),
        };
        let canonical = merge::canonical_speakers(pool, call.as_uuid()).await?;
        let of_call =
            |number: u8| RemoteSpeaker::OfCall(canonical.get(&number).copied().unwrap_or(number));
        let captures = std::iter::once(&naming)
            .chain(&others)
            .enumerate()
            .map(|(position, capture)| {
                // The first is the naming line's capture.
                let is_naming = position == 0;
                let numbers = if is_naming {
                    BTreeMap::new()
                } else {
                    matched_numbers(&capture.diarization.voices, &naming.diarization.voices)
                };
                CaptureTurns {
                    capture_started_at: capture.capture_started_at,
                    clock_started_at: capture.clock_started_at,
                    turns: capture
                        .diarization
                        .turns
                        .iter()
                        .map(|turn| CallTurn {
                            speaker: if is_naming {
                                of_call(turn.speaker)
                            } else {
                                numbers
                                    .get(&turn.speaker)
                                    .map_or(RemoteSpeaker::Unmatched(turn.speaker), |number| {
                                        of_call(*number)
                                    })
                            },
                            start_ms: turn.start_ms,
                            end_ms: turn.end_ms,
                        })
                        .collect(),
                }
            })
            .collect();
        let display_names = speakers::display_names(pool, call.as_uuid()).await?;
        Ok(SpeakersOfCall::Numbered(Self {
            captures,
            display_names,
        }))
    }

    /// The speaker of the remote audio from `from` to `to`, in the capture that started at
    /// `capture_started_at` (`None` for the lines no closed capture holds). The speaker whose
    /// turns cover the most of the stretch wins, counted as the union of the overlaps; a tie
    /// goes to the lowest. `None` when no turn of that capture overlaps it: a stretch in a
    /// silence is never given to the nearest stranger.
    #[must_use]
    pub fn speaker(
        &self,
        capture_started_at: Option<Timestamp>,
        from: Timestamp,
        to: Timestamp,
    ) -> Option<RemoteSpeaker> {
        let capture = self
            .captures
            .iter()
            .find(|capture| capture.capture_started_at == capture_started_at)?;
        let on_clock = |at: Timestamp| {
            let ms = at.duration_since(capture.clock_started_at).as_millis();
            u32::try_from(ms.max(0)).unwrap_or(u32::MAX)
        };
        speaker_for_span(&capture.turns, on_clock(from), on_clock(to))
    }

    /// The name of the person the owner confirmed as call speaker `number`. `None` for a
    /// speaker nobody named.
    #[must_use]
    pub fn name(&self, number: u8) -> Option<&str> {
        self.display_names.get(&number).map(String::as_str)
    }
}

/// Each speaker of `voices` whose vector the naming line holds a match for, with that match's
/// number.
fn matched_numbers(voices: &[VoiceEmbedding], naming: &[VoiceEmbedding]) -> BTreeMap<u8, u8> {
    voices
        .iter()
        .filter_map(|voice| {
            let candidates: Vec<&VoiceEmbedding> = naming
                .iter()
                .filter(|named| named.model == voice.model)
                .collect();
            let vectors: Vec<&[f32]> = candidates
                .iter()
                .map(|named| named.vector.as_slice())
                .collect();
            let index = same_voice_in(&voice.vector, &vectors)?;
            Some((voice.speaker, candidates.get(index)?.speaker))
        })
        .collect()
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
