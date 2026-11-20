//! Forgetting a person's voice (decision 58): in one transaction, the person's vectors leave the
//! stored diarization lines, every voice match to the person is withdrawn, and the stored voices
//! are deleted. The stored voices are the references that find the person in each line, so they
//! go in the same commit as the erase: a retry after a failure finds them again, and a forget
//! that committed leaves none to match another person by.

use lifefs_core::CallId;
use lifefs_core::speaker::VoiceEmbedding;
use lifefs_store::voice_redaction::{VoiceToErase, redact_voice_vectors_in};
use pgvector::Vector;
use sqlx::{PgPool, Postgres, Row as _, Transaction};
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::{PersonId, person_exists};
use crate::speakers::{self, SpeakerAssignment};
use crate::voiceprint::same_voice_in;

/// What [`forget_voice`] removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgottenVoice {
    /// Stored voices of the person deleted.
    pub deleted_voices: u64,
    /// Voice vectors erased from stored diarization lines.
    pub erased_vectors: u64,
}

/// Erases the person's voice vectors from the stored lines, withdraws every voice match to the
/// person (a `suggested` speaker goes back to `unassigned`), and deletes the person's stored
/// voices. The person and the speakers the owner confirmed as them stay.
///
/// # Errors
/// [`SpeakersError::UnknownPerson`], [`SpeakersError::Stored`] for a stored value out of range,
/// or [`SpeakersError::Database`]. On any error nothing is changed.
pub async fn forget_voice(
    pool: &PgPool,
    person_id: PersonId,
) -> Result<ForgottenVoice, SpeakersError> {
    if !person_exists(pool, person_id).await? {
        return Err(SpeakersError::UnknownPerson {
            person_id: person_id.0,
        });
    }
    let mut transaction = pool.begin().await?;
    // The erase takes the call book lock first, as the diarization intake does, so the two
    // take their locks in one order.
    let voices = voices_to_erase(&mut transaction, person_id).await?;
    let redaction = redact_voice_vectors_in(&mut transaction, &voices, same_voice_in).await?;
    withdraw_matches(&mut transaction, person_id).await?;
    let deleted = sqlx::query("DELETE FROM voiceprints WHERE person_id = $1")
        .bind(person_id.0)
        .execute(&mut *transaction)
        .await?;
    // Every enrolment belongs to a voiceprint and went with it; this catches none in a sound
    // store, and keeps the forget whole if one is left.
    sqlx::query("DELETE FROM voice_enrollments WHERE person_id = $1")
        .bind(person_id.0)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(ForgottenVoice {
        deleted_voices: deleted.rows_affected(),
        erased_vectors: redaction.erased_vectors,
    })
}

async fn withdraw_matches(
    transaction: &mut Transaction<'_, Postgres>,
    person_id: PersonId,
) -> Result<(), SpeakersError> {
    let matched: Vec<(Uuid, i16)> = sqlx::query_as(
        "SELECT call_id, speaker FROM speakers
         WHERE person_id = $1 AND identity = 'suggested'
         ORDER BY call_id, speaker FOR UPDATE",
    )
    .bind(person_id.0)
    .fetch_all(&mut **transaction)
    .await?;
    for (call_id, speaker) in matched {
        let speaker = speakers::speaker_number(speaker)?;
        speakers::set_assignment_in(
            transaction,
            call_id,
            speaker,
            &SpeakerAssignment::Unassigned,
        )
        .await?;
    }
    Ok(())
}

/// The speakers whose voice vectors are the person's: the speakers a voice was stored from,
/// with that voice, the speakers the owner confirmed as the person, and the speakers merged into
/// one of those. A speaker a voice match only suggested is someone else until the owner says so,
/// and keeps its vector.
async fn voices_to_erase(
    transaction: &mut Transaction<'_, Postgres>,
    person_id: PersonId,
) -> Result<Vec<VoiceToErase>, SpeakersError> {
    let rows = sqlx::query(
        "WITH of_person AS (
           SELECT call_id, speaker FROM voice_enrollments WHERE person_id = $1
           UNION
           SELECT call_id, speaker FROM speakers WHERE person_id = $1 AND identity = 'confirmed'
         ), with_aliases AS (
           SELECT call_id, speaker FROM of_person
           UNION
           SELECT a.call_id, a.alias_speaker FROM speaker_aliases a
           JOIN of_person p ON p.call_id = a.call_id AND p.speaker = a.canonical_speaker
         )
         SELECT t.call_id, t.speaker, v.model, v.embedding FROM with_aliases t
         LEFT JOIN voice_enrollments e
           ON e.call_id = t.call_id AND e.speaker = t.speaker AND e.person_id = $1
         LEFT JOIN voiceprints v ON v.id = e.voiceprint_id
         ORDER BY t.call_id, t.speaker",
    )
    .bind(person_id.0)
    .fetch_all(&mut **transaction)
    .await?;
    let mut voices = Vec::with_capacity(rows.len());
    for row in &rows {
        let speaker = speakers::speaker_number(row.try_get("speaker")?)?;
        let model: Option<String> = row.try_get("model")?;
        let embedding: Option<Vector> = row.try_get("embedding")?;
        let stored_voice = model
            .zip(embedding)
            .map(|(model, embedding)| VoiceEmbedding {
                speaker,
                model,
                vector: embedding.to_vec(),
            });
        voices.push(VoiceToErase {
            call: CallId::from_uuid(row.try_get("call_id")?),
            speaker,
            stored_voice,
        });
    }
    Ok(voices)
}
