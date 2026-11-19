//! Whose voice a call's speaker has: a stored voice near enough becomes a suggestion, and a
//! very near one a label. This module reads stored voices and never writes one.
//!
//! The numbers are mrec's. A match needs a cosine similarity of [`MATCH_THRESHOLD`] and a lead
//! of [`MATCH_MARGIN`] over the next person (`crates/speakers/src/voice.rs`). From
//! [`AUTO_LABEL_THRESHOLD`] up the match is applied as a label the owner can review; below it
//! the match is a suggestion (`engine/src/modules/speakers/identify.rs`).

use std::collections::BTreeSet;

use lifefs_core::speaker::VoiceEmbedding;
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::PersonId;
use crate::speakers::{self, SpeakerAssignment};
use crate::voiceprint::{self, VoiceMatch};

/// The lowest cosine similarity that counts as the same voice.
pub const MATCH_THRESHOLD: f32 = 0.65;
/// How far the best person must lead the next one. Two people this close are not told apart.
pub const MATCH_MARGIN: f32 = 0.08;
/// From this similarity up the person is set as the speaker's label without a question.
pub const AUTO_LABEL_THRESHOLD: f32 = 0.95;

/// The best person and the runner-up are enough for the margin.
const CANDIDATE_LIMIT: u8 = 2;

/// What the stored voices say about one speaker of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identification {
    NoMatch,
    Suggest { person_id: PersonId },
    AutoLabel { person_id: PersonId },
}

/// Decides from the nearest people, one entry per person in any order.
#[must_use]
pub fn decide(matches: &[VoiceMatch]) -> Identification {
    // A NaN similarity (a stored vector with no direction) passes every `<` test below, so it
    // is no candidate at all.
    let mut ranked: Vec<&VoiceMatch> = matches
        .iter()
        .filter(|voice_match| voice_match.similarity.is_finite())
        .collect();
    ranked.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
    let Some(best) = ranked.first() else {
        return Identification::NoMatch;
    };
    // With one stored person there is no runner-up, and mrec counts the lead from -1.
    let runner_up_similarity = ranked.get(1).map_or(-1.0, |runner_up| runner_up.similarity);
    if best.similarity < MATCH_THRESHOLD || best.similarity - runner_up_similarity < MATCH_MARGIN {
        return Identification::NoMatch;
    }
    if best.similarity >= AUTO_LABEL_THRESHOLD {
        Identification::AutoLabel {
            person_id: best.person_id,
        }
    } else {
        Identification::Suggest {
            person_id: best.person_id,
        }
    }
}

/// Matches each voice of the call against the stored voices and writes the suggestion or the
/// label. A person is given to one speaker of a call only: the nearest voice wins, and a person
/// the owner already confirmed in this call is given to no other speaker.
///
/// # Errors
/// [`SpeakersError::WrongVectorLength`] or [`SpeakersError::Database`].
pub async fn identify_call(
    pool: &PgPool,
    call_id: Uuid,
    voices: &[VoiceEmbedding],
) -> Result<(), SpeakersError> {
    let mut taken_people = confirmed_people(pool, call_id).await?;
    let mut candidates = Vec::new();
    for voice in voices {
        let matches = voiceprint::nearest(pool, voice, CANDIDATE_LIMIT).await?;
        let best_similarity = matches
            .iter()
            .map(|voice_match| voice_match.similarity)
            .filter(|similarity| similarity.is_finite())
            .fold(-1.0, f32::max);
        candidates.push((best_similarity, voice.speaker, decide(&matches)));
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, speaker, identification) in candidates {
        let assignment = match identification {
            Identification::NoMatch => continue,
            Identification::Suggest { person_id } => {
                (person_id, SpeakerAssignment::SuggestedPerson { person_id })
            }
            Identification::AutoLabel { person_id } => {
                (person_id, SpeakerAssignment::AutoLabelled { person_id })
            }
        };
        if taken_people.insert(assignment.0.0) {
            speakers::set_assignment(pool, call_id, speaker, &assignment.1).await?;
        }
    }
    Ok(())
}

async fn confirmed_people(pool: &PgPool, call_id: Uuid) -> Result<BTreeSet<Uuid>, SpeakersError> {
    let confirmed = speakers::list_speakers(pool, call_id)
        .await?
        .into_iter()
        .filter_map(|speaker| match speaker.assignment {
            SpeakerAssignment::Confirmed { person_id } => Some(person_id.0),
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedPerson { .. }
            | SpeakerAssignment::SuggestedName { .. }
            | SpeakerAssignment::AutoLabelled { .. }
            | SpeakerAssignment::MarkedUnknown => None,
        })
        .collect();
    Ok(confirmed)
}
