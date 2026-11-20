//! Whose voice a call's speaker has: a stored voice near enough becomes a suggestion. This
//! module reads stored voices and never writes one.
//!
//! The numbers are mrec's. A match needs a cosine similarity of [`MATCH_THRESHOLD`] to the
//! person's average voice and a lead of [`MATCH_MARGIN`] over the next person
//! (`crates/speakers/src/voice.rs`). A match is always a suggestion the owner answers, however
//! near (decision 66): the voice score alone sets no label until name evidence is fused with it.

use std::collections::BTreeSet;

use lifefs_core::speaker::VoiceEmbedding;
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::PersonId;
use crate::speakers::{self, SpeakerAssignment};
use crate::voiceprint::{self, VoiceMatch};

/// The lowest cosine similarity that counts as the same voice.
pub(crate) const MATCH_THRESHOLD: f32 = 0.65;
/// How far the best person must lead the next one. Two people this close are not told apart.
pub(crate) const MATCH_MARGIN: f32 = 0.08;

/// The best person and the runner-up are enough for the margin.
const CANDIDATE_LIMIT: u8 = 2;

/// What the stored voices say about one speaker of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Identification {
    NoMatch,
    Suggest { person_id: PersonId },
}

/// Decides from the nearest people, one entry per person in any order.
#[must_use]
pub(crate) fn decide(matches: &[VoiceMatch]) -> Identification {
    // A NaN similarity (a vector with no direction) passes every `<` test below, so it is no
    // candidate at all.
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
    Identification::Suggest {
        person_id: best.person_id,
    }
}

/// Matches each voice of the call against the stored voices and writes the suggestions. A
/// person is given to one speaker of a call only: the nearest voice wins, and a person the
/// owner already confirmed in this call is given to no other speaker. A speaker with no match,
/// or whose match went to another speaker, loses an older voice match. A speaker merged into
/// another is skipped.
///
/// # Errors
/// As [`voiceprint::nearest`] and [`speakers::set_assignment`].
pub(crate) async fn identify_call(
    pool: &PgPool,
    call_id: Uuid,
    voices: &[VoiceEmbedding],
) -> Result<(), SpeakersError> {
    let speakers_with_voice: BTreeSet<u8> = voices.iter().map(|voice| voice.speaker).collect();
    let (mut taken_people, owner_decided) =
        owner_decisions(pool, call_id, &speakers_with_voice).await?;
    let aliases = crate::merge::canonical_speakers(pool, call_id).await?;
    let mut candidates = Vec::new();
    // A speaker left out keeps what it holds, so its voice must not take a person another
    // speaker of the call could be suggested as.
    for voice in voices.iter().filter(|voice| {
        !aliases.contains_key(&voice.speaker) && !owner_decided.contains(&voice.speaker)
    }) {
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
        match identification {
            Identification::Suggest { person_id } if taken_people.insert(person_id.0) => {
                let assignment = SpeakerAssignment::SuggestedPerson { person_id };
                speakers::set_assignment(pool, call_id, speaker, &assignment).await?;
            }
            Identification::Suggest { .. } | Identification::NoMatch => {
                speakers::withdraw_voice_match(pool, call_id, speaker).await?;
            }
        }
    }
    Ok(())
}

/// The people no new voice match may take, and the speakers left out of matching. A person is
/// taken when the owner confirmed them in the call, or a speaker with no voice in this line
/// still holds a voice match to them. A speaker is left out when the owner decided it (confirmed
/// or marked unknown) or the name agent named it: that evidence is not overwritten by a voice.
async fn owner_decisions(
    pool: &PgPool,
    call_id: Uuid,
    voiced: &BTreeSet<u8>,
) -> Result<(BTreeSet<Uuid>, BTreeSet<u8>), SpeakersError> {
    let mut taken_people = BTreeSet::new();
    let mut left_out = BTreeSet::new();
    for speaker in speakers::list_speakers(pool, call_id).await? {
        match speaker.assignment {
            SpeakerAssignment::Confirmed { person_id } => {
                taken_people.insert(person_id.0);
                left_out.insert(speaker.speaker);
            }
            SpeakerAssignment::SuggestedPerson { person_id } => {
                if !voiced.contains(&speaker.speaker) {
                    taken_people.insert(person_id.0);
                }
            }
            SpeakerAssignment::MarkedUnknown | SpeakerAssignment::SuggestedName { .. } => {
                left_out.insert(speaker.speaker);
            }
            SpeakerAssignment::Unassigned => {}
        }
    }
    Ok((taken_people, left_out))
}
