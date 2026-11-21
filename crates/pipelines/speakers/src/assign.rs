//! The owner's decisions: this speaker is this person, and this speaker is nobody to name.
//!
//! This is the only caller of [`crate::voiceprint::enroll_in`]. A voice vector is stored only
//! when the owner assigns a speaker with [`RememberVoice::Remember`].

use lifefs_core::{CallId, ObservationId};
use lifefs_store::call_audio::{NamingCheck, pin_naming_line_in};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::SpeakersError;
use crate::align::spoken_ms;
use crate::people::{PersonId, person_locked};
use crate::speakers::{self, SpeakerAssignment, set_assignment_in};
use crate::voiceprint;

/// Whether the owner asked to keep the speaker's voice for later calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RememberVoice {
    Remember,
    DoNotRemember,
}

/// Confirms `speaker` of the call as the person, in one transaction, and pins the call's naming
/// line (decision 98). With [`RememberVoice::Remember`] the speaker's voice vector from the
/// call's diarization is stored for the person in the same transaction, so a failure leaves
/// neither.
///
/// The locks follow the forget's order: the person row, then the call book (an open call's pin),
/// then the speaker rows, then the voiceprints. The vector is read from the pinned line, and a
/// call with no voice for the speaker rolls the whole transaction back, the pin included. A
/// voice stored from this speaker for another person is deleted: the owner corrected who the
/// speaker is. Another speaker of the call that a voice match gave the same
/// person loses the match.
///
/// # Errors
/// [`SpeakersError::UnknownPerson`], [`SpeakersError::UnknownSpeaker`],
/// [`SpeakersError::Invalid`] when the owner confirmed another speaker of the call as the
/// person, [`SpeakersError::NoVoiceForSpeaker`] with `Remember`,
/// [`SpeakersError::NamingLineChanged`] when `shown_naming_line` is no longer the call's naming
/// line, or [`SpeakersError::Database`].
pub async fn assign_speaker(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
    person_id: PersonId,
    remember: RememberVoice,
    shown_naming_line: Option<ObservationId>,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    // The person row first, as a forget or a person delete locks it before the call book.
    if !person_locked(&mut transaction, person_id).await? {
        return Err(SpeakersError::UnknownPerson {
            person_id: person_id.0,
        });
    }
    // Decision 98: the numbers the owner confirms stay the call's numbers, and they are the
    // numbers the owner saw.
    match pin_naming_line_in(
        &mut transaction,
        CallId::from_uuid(call_id),
        shown_naming_line,
    )
    .await?
    {
        NamingCheck::Holds => {}
        NamingCheck::Changed => return Err(SpeakersError::NamingLineChanged { call_id }),
    }
    let voice = match remember {
        RememberVoice::DoNotRemember => None,
        RememberVoice::Remember => {
            let (voice, diarization) =
                crate::diarization::voice_for_speaker_in(&mut transaction, call_id, speaker)
                    .await?;
            let spoken_ms = spoken_ms(&diarization.turns, speaker);
            Some((voice, spoken_ms))
        }
    };
    speakers::locked_assignment(&mut transaction, call_id, speaker).await?;
    release_person_in_call(&mut transaction, call_id, speaker, person_id).await?;
    voiceprint::forget_other_people_in(&mut transaction, call_id, speaker, Some(person_id)).await?;
    let confirmed = SpeakerAssignment::Confirmed { person_id };
    set_assignment_in(&mut transaction, call_id, speaker, &confirmed).await?;
    if let Some((voice, spoken_ms)) = voice {
        voiceprint::enroll_in(&mut transaction, person_id, call_id, &voice, spoken_ms).await?;
    }
    transaction.commit().await?;
    Ok(())
}

/// Marks `speaker` of the call as nobody the owner wants named, in one transaction. The
/// owner's answer replaces any earlier one, and a voice stored from the speaker for a person is
/// deleted: the owner said the speaker is not that person.
///
/// # Errors
/// [`SpeakersError::UnknownSpeaker`], [`SpeakersError::Stored`] for columns that disagree, or
/// [`SpeakersError::Database`].
pub async fn mark_speaker_unknown(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    speakers::locked_assignment(&mut transaction, call_id, speaker).await?;
    voiceprint::forget_other_people_in(&mut transaction, call_id, speaker, None).await?;
    set_assignment_in(
        &mut transaction,
        call_id,
        speaker,
        &SpeakerAssignment::MarkedUnknown,
    )
    .await?;
    transaction.commit().await?;
    Ok(())
}

/// A person is one speaker of a call. Another speaker the owner confirmed as the person refuses
/// the assign; one a voice match gave the person goes back to `unassigned`.
async fn release_person_in_call(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
    person_id: PersonId,
) -> Result<(), SpeakersError> {
    let others: Vec<i16> = sqlx::query_scalar(
        "select speaker from speakers \
         where call_id = $1 and person_id = $2 and speaker <> $3 order by speaker",
    )
    .bind(call_id)
    .bind(person_id.0)
    .bind(i16::from(speaker))
    .fetch_all(&mut **transaction)
    .await?;
    for other in others {
        let other = speakers::speaker_number(other)?;
        match speakers::locked_assignment(transaction, call_id, other).await? {
            SpeakerAssignment::Confirmed { .. } => {
                return Err(SpeakersError::Invalid {
                    field: "person_id",
                    reason: "another speaker of the meeting is confirmed as this person; merge the two speakers instead",
                });
            }
            SpeakerAssignment::SuggestedPerson { .. } => {
                set_assignment_in(transaction, call_id, other, &SpeakerAssignment::Unassigned)
                    .await?;
            }
            SpeakerAssignment::Unassigned
            | SpeakerAssignment::SuggestedName { .. }
            | SpeakerAssignment::MarkedUnknown => {}
        }
    }
    Ok(())
}
