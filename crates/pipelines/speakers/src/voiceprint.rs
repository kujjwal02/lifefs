//! Stored voices of people: the `voiceprints` and `voice_enrollments` tables.
//!
//! [`enroll_in`] is the only function that writes a voice vector, and it has one caller:
//! `assign::assign_speaker` with `RememberVoice::Remember`. A voice is stored only when the
//! owner asks for it. No vector reaches a log or an error text, and vectors are bound as the
//! `pgvector` binary type, so no statement text holds one.
//!
//! A person's score against a call's voice is the cosine similarity to the person's average
//! voice per model (decision 66): the mean of their stored vectors, each weighted by the time
//! the speaker spoke in its meeting, capped at [`MAX_MEETING_INFLUENCE_MS`]. More enrollments
//! sharpen the average instead of adding chances of a false match. Same rule as mrec
//! `crates/speakers/src/voice.rs`.

use std::collections::BTreeMap;

use lifefs_core::speaker::{VOICE_EMBEDDING_DIMS, VoiceEmbedding};
use pgvector::Vector;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::SpeakersError;
use crate::people::PersonId;

/// The most one meeting weighs in a person's average voice.
const MAX_MEETING_INFLUENCE_MS: u32 = 60_000;

/// Below this length a vector has no usable direction.
const MIN_VECTOR_NORM: f32 = f32::EPSILON;

/// One stored person whose voice is near a call's voice. `similarity` is the cosine
/// similarity, from -1 to 1, to the person's average voice of the same model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VoiceMatch {
    pub person_id: PersonId,
    pub similarity: f32,
}

/// Stores `voice` as a voice of `person_id`, taken from the voice's speaker in `call_id`, who
/// spoke `spoken_ms` in the call. A second call for the same person, call and speaker stores
/// nothing.
///
/// # Errors
/// As [`checked_vector`], or [`SpeakersError::Database`].
pub(crate) async fn enroll_in(
    transaction: &mut Transaction<'_, Postgres>,
    person_id: PersonId,
    call_id: Uuid,
    voice: &VoiceEmbedding,
    spoken_ms: u32,
) -> Result<(), SpeakersError> {
    checked_vector(voice)?;
    let enrolled_before = sqlx::query_scalar!(
        "SELECT id FROM voice_enrollments WHERE person_id = $1 AND call_id = $2 AND speaker = $3",
        person_id.0,
        call_id,
        i16::from(voice.speaker),
    )
    .fetch_optional(&mut **transaction)
    .await?;
    if enrolled_before.is_some() {
        return Ok(());
    }
    let voiceprint_id = sqlx::query_scalar!(
        "INSERT INTO voiceprints (id, person_id, model, embedding, call_id)
         VALUES (gen_random_uuid(), $1, $2, $3, $4) RETURNING id",
        person_id.0,
        voice.model,
        // `vector` comes from the pgvector extension, so the macro needs its Rust type named.
        Vector::from(voice.vector.clone()) as Vector,
        call_id,
    )
    .fetch_one(&mut **transaction)
    .await?;
    sqlx::query!(
        "INSERT INTO voice_enrollments (id, voiceprint_id, person_id, call_id, speaker, spoken_ms)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5)",
        voiceprint_id,
        person_id.0,
        call_id,
        i16::from(voice.speaker),
        i64::from(spoken_ms),
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// Deletes the voices stored from speaker `speaker` of `call_id` for anyone but `kept`: the
/// owner corrected who the speaker is, so an earlier person must not keep that voice. `None`
/// keeps nobody's: the owner marked the speaker unknown.
///
/// # Errors
/// [`SpeakersError::Database`].
pub(crate) async fn forget_other_people_in(
    transaction: &mut Transaction<'_, Postgres>,
    call_id: Uuid,
    speaker: u8,
    kept: Option<PersonId>,
) -> Result<(), SpeakersError> {
    // The enrolment row goes with its voiceprint through the foreign key's cascade.
    sqlx::query!(
        "DELETE FROM voiceprints WHERE id IN (
           SELECT voiceprint_id FROM voice_enrollments
           WHERE call_id = $1 AND speaker = $2 AND person_id IS DISTINCT FROM $3)",
        call_id,
        i16::from(speaker),
        kept.map(|person| person.0),
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// The people whose average voice of the same model is nearest to `voice`, best first, at most
/// `limit`. Each person appears once, so the second entry is another person. A person whose
/// average has no direction is left out.
///
/// # Errors
/// As [`checked_vector`], or [`SpeakersError::Database`].
pub(crate) async fn nearest(
    pool: &PgPool,
    voice: &VoiceEmbedding,
    limit: u8,
) -> Result<Vec<VoiceMatch>, SpeakersError> {
    checked_vector(voice)?;
    // `vector` comes from the pgvector extension, so the macro needs its Rust type named.
    let rows = sqlx::query!(
        r#"SELECT v.person_id, v.embedding AS "embedding: Vector", e.spoken_ms
           FROM voiceprints v
           JOIN voice_enrollments e ON e.voiceprint_id = v.id
           WHERE v.model = $1"#,
        voice.model,
    )
    .fetch_all(pool)
    .await?;
    let mut voices_by_person: BTreeMap<PersonId, Vec<(f32, Vec<f32>)>> = BTreeMap::new();
    for row in rows {
        voices_by_person
            .entry(PersonId(row.person_id))
            .or_default()
            .push((meeting_weight(row.spoken_ms), row.embedding.to_vec()));
    }
    let mut matches: Vec<VoiceMatch> = voices_by_person
        .into_iter()
        .filter_map(|(person_id, voices)| {
            let similarity = cosine_similarity(&voice.vector, &average_voice(&voices));
            similarity.is_finite().then_some(VoiceMatch {
                person_id,
                similarity,
            })
        })
        .collect();
    matches.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then(a.person_id.cmp(&b.person_id))
    });
    matches.truncate(usize::from(limit));
    Ok(matches)
}

/// The weight of one meeting's voice: the time spoken, capped at [`MAX_MEETING_INFLUENCE_MS`].
fn meeting_weight(spoken_ms: i64) -> f32 {
    // The cap is below `u16::MAX`, so the weight converts to `f32` without loss.
    let capped_ms = spoken_ms.clamp(0, i64::from(MAX_MEETING_INFLUENCE_MS));
    u16::try_from(capped_ms).map_or(0.0, f32::from)
}

/// The weighted mean of the unit vectors. With every weight zero each vector counts the same.
fn average_voice(voices: &[(f32, Vec<f32>)]) -> Vec<f32> {
    let total_weight: f32 = voices.iter().map(|(weight, _)| weight).sum();
    let mut average = vec![0.0_f32; VOICE_EMBEDDING_DIMS];
    for (weight, vector) in voices {
        let weight = if total_weight > 0.0 { *weight } else { 1.0 };
        let norm = norm(vector);
        if norm <= MIN_VECTOR_NORM {
            continue;
        }
        for (sum, number) in average.iter_mut().zip(vector) {
            *sum += weight * number / norm;
        }
    }
    average
}

/// The cosine similarity of two vectors. NaN when either has no direction;
/// [`crate::identify::decide`] drops a NaN.
fn cosine_similarity(first: &[f32], second: &[f32]) -> f32 {
    let dot: f32 = first.iter().zip(second).map(|(a, b)| a * b).sum();
    let first_norm = norm(first);
    let second_norm = norm(second);
    if first_norm <= MIN_VECTOR_NORM || second_norm <= MIN_VECTOR_NORM {
        return f32::NAN;
    }
    dot / (first_norm * second_norm)
}

/// The index of the vector in `candidates` that is `reference`'s voice: the nearest, when its
/// cosine similarity reaches [`crate::identify::MATCH_THRESHOLD`] and leads the next by
/// [`crate::identify::MATCH_MARGIN`], the rule [`crate::identify::decide`] applies to people.
#[must_use]
pub(crate) fn same_voice_in(reference: &[f32], candidates: &[&[f32]]) -> Option<usize> {
    let mut scored: Vec<(f32, usize)> = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| (cosine_similarity(reference, candidate), index))
        .filter(|(similarity, _)| similarity.is_finite())
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (best, index) = *scored.first()?;
    let runner_up = scored.get(1).map_or(-1.0, |(similarity, _)| *similarity);
    let leads = best - runner_up >= crate::identify::MATCH_MARGIN;
    (best >= crate::identify::MATCH_THRESHOLD && leads).then_some(index)
}

fn norm(numbers: &[f32]) -> f32 {
    numbers
        .iter()
        .map(|number| number * number)
        .sum::<f32>()
        .sqrt()
}

/// Checks a voice vector before any write or compare: [`VOICE_EMBEDDING_DIMS`] numbers, every
/// one finite, and a direction. The error names the rule, never a number.
///
/// # Errors
/// [`SpeakersError::WrongVectorLength`], or [`SpeakersError::Invalid`] with field
/// `voices.vector`.
fn checked_vector(voice: &VoiceEmbedding) -> Result<(), SpeakersError> {
    if voice.vector.len() != VOICE_EMBEDDING_DIMS {
        return Err(SpeakersError::WrongVectorLength {
            dims: voice.vector.len(),
        });
    }
    vector_fault(voice).map_or(Ok(()), |reason| {
        Err(SpeakersError::Invalid {
            field: "voices.vector",
            reason,
        })
    })
}

/// The rule a voice vector breaks, if any.
pub(crate) fn vector_fault(voice: &VoiceEmbedding) -> Option<&'static str> {
    if voice.vector.len() != VOICE_EMBEDDING_DIMS {
        return Some("must hold 512 numbers");
    }
    if voice.vector.iter().any(|number| !number.is_finite()) {
        return Some("must hold finite numbers only");
    }
    // Cosine distance to a vector with no direction is NaN. Same rule as mrec `voice.rs`.
    let length = norm(&voice.vector);
    if length <= MIN_VECTOR_NORM {
        return Some("must not be a zero vector");
    }
    // Finite numbers whose squares overflow `f32` give an infinite length and a NaN cosine.
    if !length.is_finite() {
        return Some("must hold numbers small enough to square");
    }
    None
}
