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
