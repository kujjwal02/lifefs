//! The one exception to immutable observations: erasing voice vectors from stored `Diarization`
//! call audio lines (decision 58).
//!
//! When the owner makes lifefs forget a person's voice, the vectors of that person's speakers
//! must leave the observations too, or the voiceprint could be rebuilt from them.
//! [`redact_voice_vectors`] is the only function that changes a stored observation. It removes
//! the `voices` entries of the given speakers and nothing else: the line, its time and its
//! speaker turns stay, so transcripts keep their speaker labels. The row's bytes, body and
//! content hash change together, and `observation_voice_redactions` records each erased vector
//! by observation, speaker number and UTC time. No vector reaches a log or an error text.
//!
//! The desktop's copy of the line is not touched; it is listed in `docs/tech-debt.md`.

use std::collections::{BTreeMap, BTreeSet};

use lifefs_core::{CallAudioLine, CallId, ClosedSet, SourceKind};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::call_audio::{calls_sharing_key, owning_call, read_body, said_at};
use crate::{Result, Store, calls};

/// What [`redact_voice_vectors`] erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceRedaction {
    /// Voice vectors removed from stored lines by this call. Zero on a repeat.
    pub erased_vectors: u64,
}

/// Erases the voice vector of each `(call, speaker)` pair from every stored `Diarization` line
/// the ownership rule gives the call, in one transaction. A pair with no stored vector changes
/// nothing, so a repeat erases nothing and records nothing. A call that does not exist is
/// skipped.
///
/// # Errors
/// [`crate::Error::Corrupt`] for a stored body that is no call audio line,
/// [`crate::Error::Json`] when a line cannot be encoded, or [`crate::Error::Database`]. On any
/// error nothing is changed.
pub async fn redact_voice_vectors(
    store: &Store,
    speakers: &[(CallId, u8)],
) -> Result<VoiceRedaction> {
    let mut speakers_by_call: BTreeMap<Uuid, BTreeSet<u8>> = BTreeMap::new();
    for (call, speaker) in speakers {
        speakers_by_call
            .entry(call.as_uuid())
            .or_default()
            .insert(*speaker);
    }
    let mut transaction = store.pool.begin().await?;
    // The call book lock keeps the ownership rule's answer fixed while lines are rewritten.
    calls::lock(&mut transaction).await?;
    let mut erased_vectors = 0_u64;
    for (call, call_speakers) in &speakers_by_call {
        erased_vectors +=
            redact_call(&mut transaction, CallId::from_uuid(*call), call_speakers).await?;
    }
    transaction.commit().await?;
    Ok(VoiceRedaction { erased_vectors })
}

async fn redact_call(
    connection: &mut PgConnection,
    call: CallId,
    speakers: &BTreeSet<u8>,
) -> Result<u64> {
    let key: Option<String> = sqlx::query_scalar("SELECT meeting_key FROM calls WHERE id = $1")
        .bind(call.as_uuid())
        .fetch_optional(&mut *connection)
        .await?;
    let Some(key) = key else {
        return Ok(0);
    };
    let calls_of_key = calls_sharing_key(connection, &key).await?;
    let stored_lines = sqlx::query(
        "SELECT id, raw FROM observations
         WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = 'diarization'
         ORDER BY id FOR UPDATE",
    )
    .bind(SourceKind::CallAudio.as_str())
    .bind(&key)
    .fetch_all(&mut *connection)
    .await?;
    let mut erased_vectors = 0_u64;
    for stored_line in &stored_lines {
        let observation: Uuid = stored_line.try_get("id")?;
        let raw: Vec<u8> = stored_line.try_get("raw")?;
        let line = read_body(&raw)?;
        if owning_call(&calls_of_key, said_at(&line)) != Some(call) {
            continue;
        }
        let Some((redacted_line, erased_speakers)) = without_voices(line, speakers) else {
            continue;
        };
        write_redacted(connection, observation, &redacted_line, &erased_speakers).await?;
        erased_vectors += u64::try_from(erased_speakers.len()).unwrap_or(u64::MAX);
    }
    Ok(erased_vectors)
}

/// The line with the voice vectors of `speakers` removed, and the speaker numbers that lost
/// one. `None` when the line holds no vector of these speakers, so it must not be rewritten.
fn without_voices(
    line: CallAudioLine,
    speakers: &BTreeSet<u8>,
) -> Option<(CallAudioLine, BTreeSet<u8>)> {
    match line {
        CallAudioLine::Diarization {
            call_key,
            at,
            turns,
            mut voices,
        } => {
            let erased_speakers: BTreeSet<u8> = voices
                .iter()
                .map(|voice| voice.speaker)
                .filter(|speaker| speakers.contains(speaker))
                .collect();
            if erased_speakers.is_empty() {
                return None;
            }
            voices.retain(|voice| !erased_speakers.contains(&voice.speaker));
            let redacted_line = CallAudioLine::Diarization {
                call_key,
                at,
                turns,
                voices,
            };
            Some((redacted_line, erased_speakers))
        }
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => None,
    }
}

/// Replaces the observation's bytes, body and hash with the redacted line and records each
/// erased speaker. The hash still covers the stored bytes, so the desktop's copy of the first
/// line, sent again, is a conflict and is never applied.
async fn write_redacted(
    connection: &mut PgConnection,
    observation: Uuid,
    redacted_line: &CallAudioLine,
    erased_speakers: &BTreeSet<u8>,
) -> Result<()> {
    let raw = serde_json::to_vec(redacted_line)?;
    let body = serde_json::to_value(redacted_line)?;
    let sha256 = Sha256::digest(&raw).to_vec();
    sqlx::query("UPDATE observations SET raw = $2, body = $3, content_sha256 = $4 WHERE id = $1")
        .bind(observation)
        .bind(&raw)
        .bind(&body)
        .bind(&sha256)
        .execute(&mut *connection)
        .await?;
    for speaker in erased_speakers {
        sqlx::query(
            "INSERT INTO observation_voice_redactions (observation_id, speaker)
             VALUES ($1, $2) ON CONFLICT (observation_id, speaker) DO NOTHING",
        )
        .bind(observation)
        .bind(i16::from(*speaker))
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}
