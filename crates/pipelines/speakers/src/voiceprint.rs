//! Stored voices of people: the `voiceprints` and `voice_enrollments` tables.
//!
//! [`enroll`] is the only function that writes a voice vector, and it has one caller:
//! `assign::assign_speaker` with `RememberVoice::Remember`. A voice is stored only when the
//! owner asks for it. No vector reaches a log or an error text.

use lifefs_core::speaker::{VOICE_EMBEDDING_DIMS, VoiceEmbedding};
use sqlx::{PgPool, Row as _};
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::PersonId;

/// One stored person whose voice is near a call's voice. `similarity` is the cosine
/// similarity, from -1 to 1; a person with several stored voices gives the best one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceMatch {
    pub person_id: PersonId,
    pub similarity: f32,
}

/// Stores `voice` as a voice of `person_id`, taken from the voice's speaker in `call_id`. A
/// second call for the same person, call and speaker stores nothing.
///
/// # Errors
/// [`SpeakersError::WrongVectorLength`] or [`SpeakersError::Database`].
pub async fn enroll(
    pool: &PgPool,
    person_id: PersonId,
    call_id: Uuid,
    voice: &VoiceEmbedding,
) -> Result<(), SpeakersError> {
    let vector_text = vector_text(voice)?;
    let mut transaction = pool.begin().await?;
    let enrolled_before: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM voice_enrollments WHERE person_id = $1 AND call_id = $2 AND speaker = $3",
    )
    .bind(person_id.0)
    .bind(call_id)
    .bind(i16::from(voice.speaker))
    .fetch_optional(&mut *transaction)
    .await?;
    if enrolled_before.is_some() {
        return Ok(());
    }
    let voiceprint_id: Uuid = sqlx::query_scalar(
        "INSERT INTO voiceprints (id, person_id, model, embedding)
         VALUES (gen_random_uuid(), $1, $2, $3::vector) RETURNING id",
    )
    .bind(person_id.0)
    .bind(&voice.model)
    .bind(&vector_text)
    .fetch_one(&mut *transaction)
    .await?;
    sqlx::query(
        "INSERT INTO voice_enrollments (id, voiceprint_id, person_id, call_id, speaker)
         VALUES (gen_random_uuid(), $1, $2, $3, $4)",
    )
    .bind(voiceprint_id)
    .bind(person_id.0)
    .bind(call_id)
    .bind(i16::from(voice.speaker))
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

/// Deletes every stored voice of the person and the record of where each came from. Returns
/// the number of voices deleted.
///
/// # Errors
/// [`SpeakersError::Database`].
pub async fn forget_person(pool: &PgPool, person_id: PersonId) -> Result<u64, SpeakersError> {
    let mut transaction = pool.begin().await?;
    sqlx::query("DELETE FROM voice_enrollments WHERE person_id = $1")
        .bind(person_id.0)
        .execute(&mut *transaction)
        .await?;
    let deleted = sqlx::query("DELETE FROM voiceprints WHERE person_id = $1")
        .bind(person_id.0)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(deleted.rows_affected())
}

/// The people whose stored voice of the same model is nearest to `voice`, best first, at most
/// `limit`. Each person appears once, so the second entry is another person.
///
/// # Errors
/// [`SpeakersError::WrongVectorLength`] or [`SpeakersError::Database`].
pub async fn nearest(
    pool: &PgPool,
    voice: &VoiceEmbedding,
    limit: u8,
) -> Result<Vec<VoiceMatch>, SpeakersError> {
    let vector_text = vector_text(voice)?;
    let rows = sqlx::query(
        "SELECT person_id, max(1 - (embedding <=> $1::vector))::real AS similarity
         FROM voiceprints WHERE model = $2
         GROUP BY person_id ORDER BY similarity DESC, person_id LIMIT $3",
    )
    .bind(&vector_text)
    .bind(&voice.model)
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(VoiceMatch {
                person_id: PersonId(row.try_get("person_id")?),
                similarity: row.try_get("similarity")?,
            })
        })
        .collect()
}

/// The vector as pgvector's text form. The length is checked here so a wrong vector fails with
/// its length, not with a database error that could quote the numbers.
/// Below this length a vector has no usable direction.
const MIN_VECTOR_NORM: f64 = f64::EPSILON;

fn vector_text(voice: &VoiceEmbedding) -> Result<String, SpeakersError> {
    if voice.vector.len() != VOICE_EMBEDDING_DIMS {
        return Err(SpeakersError::WrongVectorLength {
            dims: voice.vector.len(),
        });
    }
    if voice.vector.iter().any(|number| !number.is_finite()) {
        return Err(SpeakersError::Invalid {
            field: "voice.vector",
            reason: "every number must be finite",
        });
    }
    // Cosine distance to a vector with no direction is NaN. Same rule as mrec `voice.rs`.
    let norm = voice
        .vector
        .iter()
        .map(|number| f64::from(*number).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm <= MIN_VECTOR_NORM {
        return Err(SpeakersError::Invalid {
            field: "voice.vector",
            reason: "must not be a zero vector",
        });
    }
    let numbers: Vec<String> = voice.vector.iter().map(f32::to_string).collect();
    Ok(format!("[{}]", numbers.join(",")))
}
