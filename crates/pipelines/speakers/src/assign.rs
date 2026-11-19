//! The owner's decisions: this speaker is this person, and forget this person's voice.
//!
//! This is the only caller of [`crate::voiceprint::enroll`]. A voice vector is stored only when
//! the owner assigns a speaker with [`RememberVoice::Remember`].

use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::{PersonId, person_exists};
use crate::speakers::{SpeakerAssignment, set_assignment};

/// Whether the owner asked to keep the speaker's voice for later calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RememberVoice {
    Remember,
    DoNotRemember,
}

/// Confirms `speaker` of the call as the person. With [`RememberVoice::Remember`] the speaker's
/// voice vector from the call's diarization is stored for the person.
///
/// The vector is read before any write, so a call with no voice for the speaker fails with
/// nothing changed. The speaker is confirmed before the voice is stored, so no voice is ever
/// stored for an assignment that did not happen.
///
/// # Errors
/// [`SpeakersError::UnknownPerson`], [`SpeakersError::UnknownSpeaker`],
/// [`SpeakersError::NoDiarization`] or [`SpeakersError::NoVoiceForSpeaker`] with `Remember`,
/// [`SpeakersError::Database`] when a read or write fails.
pub async fn assign_speaker(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
    person_id: PersonId,
    remember: RememberVoice,
) -> Result<(), SpeakersError> {
    if !person_exists(pool, person_id).await? {
        return Err(SpeakersError::UnknownPerson {
            person_id: person_id.0,
        });
    }
    let confirmed = SpeakerAssignment::Confirmed { person_id };
    match remember {
        RememberVoice::DoNotRemember => set_assignment(pool, call_id, speaker, &confirmed).await,
        RememberVoice::Remember => {
            let voice = crate::diarization::voice_for_speaker(pool, call_id, speaker).await?;
            set_assignment(pool, call_id, speaker, &confirmed).await?;
            crate::voiceprint::enroll(pool, person_id, call_id, &voice).await?;
            Ok(())
        }
    }
}

/// Deletes every stored voice of the person. Returns the count of voiceprints deleted. The
/// person and the speakers already confirmed as them stay.
///
/// # Errors
/// [`SpeakersError::UnknownPerson`], [`SpeakersError::Database`] when the delete fails.
pub async fn forget_voice(pool: &PgPool, person_id: PersonId) -> Result<u64, SpeakersError> {
    if !person_exists(pool, person_id).await? {
        return Err(SpeakersError::UnknownPerson {
            person_id: person_id.0,
        });
    }
    crate::voiceprint::forget_person(pool, person_id).await
}

/// Every `(call, speaker)` whose voice vector is the person's: the speakers a voice was stored
/// from, the speakers tied to the person (suggested, auto labelled or confirmed), and the
/// speakers merged into one of those. The caller erases these vectors from the stored
/// diarization lines before [`forget_voice`], which deletes the enrolment rows this reads.
///
/// # Errors
/// [`SpeakersError::Stored`] for a speaker number outside 0 to 255, or
/// [`SpeakersError::Database`].
pub async fn voiced_speakers(
    pool: &PgPool,
    person_id: PersonId,
) -> Result<Vec<(Uuid, u8)>, SpeakersError> {
    let stored: Vec<(Uuid, i16)> = sqlx::query_as(
        "WITH of_person AS (
           SELECT call_id, speaker FROM voice_enrollments WHERE person_id = $1
           UNION
           SELECT call_id, speaker FROM speakers WHERE person_id = $1
         )
         SELECT call_id, speaker FROM of_person
         UNION
         SELECT a.call_id, a.alias_speaker FROM speaker_aliases a
         JOIN of_person p ON p.call_id = a.call_id AND p.speaker = a.canonical_speaker",
    )
    .bind(person_id.0)
    .fetch_all(pool)
    .await?;
    stored
        .into_iter()
        .map(|(call_id, speaker)| {
            u8::try_from(speaker)
                .map(|speaker| (call_id, speaker))
                .map_err(|_| SpeakersError::Stored("speaker number outside 0 to 255".to_owned()))
        })
        .collect()
}
