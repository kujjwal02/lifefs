//! A call's speaker turns and voice vectors, read from the stored `Diarization` call audio
//! line. The line is an observation and the only place a call's own vectors live.
//!
//! A call audio line is tied to its call by a rule, not a row: the line's key is
//! `calls.meeting_key` and its time falls in the call. `lifefs_store::call_audio::owning_call`
//! holds that rule; [`owning_call`] here states the same rule in SQL because this crate reads
//! through a pool.

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallAudioLine, ClosedSet as _, SourceKind};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;

/// How far a line's time may fall outside its call, as `lifefs_store::call_audio` has it.
const CALL_EDGE_SLACK_S: f64 = 30.0;

/// The turns and voices of one call.
#[derive(Debug, Clone, PartialEq)]
pub struct Diarization {
    pub turns: Vec<SpeakerTurn>,
    pub voices: Vec<VoiceEmbedding>,
}

/// The call's latest diarization. `None` when the desktop sent none yet.
///
/// # Errors
/// [`SpeakersError::Stored`] for a stored body that is no call audio line, or
/// [`SpeakersError::Database`].
pub async fn for_call(pool: &PgPool, call_id: Uuid) -> Result<Option<Diarization>, SpeakersError> {
    let call_key: Option<String> =
        sqlx::query_scalar("SELECT meeting_key FROM calls WHERE id = $1")
            .bind(call_id)
            .fetch_optional(pool)
            .await?;
    let Some(call_key) = call_key else {
        return Ok(None);
    };
    let bodies: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT raw FROM observations
         WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = 'diarization'
         ORDER BY received_at DESC, id DESC",
    )
    .bind(SourceKind::CallAudio.as_str())
    .bind(&call_key)
    .fetch_all(pool)
    .await?;
    for raw in &bodies {
        // The error text names the kind of value only: the body holds voice vectors.
        let line: CallAudioLine = serde_json::from_slice(raw)
            .map_err(|_| SpeakersError::Stored("call-audio observation body".to_owned()))?;
        if let Some((at, diarization)) = diarization_of(line)
            && owning_call(pool, &call_key, at).await? == Some(call_id)
        {
            return Ok(Some(diarization));
        }
    }
    Ok(None)
}

/// The voice vector of one speaker of the call.
///
/// # Errors
/// [`SpeakersError::NoVoiceForSpeaker`] when the call has no diarization or the diarization has
/// no vector for the speaker, and as [`for_call`].
pub async fn voice_for_speaker(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
) -> Result<VoiceEmbedding, SpeakersError> {
    for_call(pool, call_id)
        .await?
        .and_then(|diarization| {
            diarization
                .voices
                .into_iter()
                .find(|voice| voice.speaker == speaker)
        })
        .ok_or(SpeakersError::NoVoiceForSpeaker { call_id, speaker })
}

/// The call that owns a call audio line of `call_key` said at `at`: a Meet or huddle call of
/// the key whose span holds `at` within the slack, the nearest first and the newest start at
/// equal distance. `None` when no call can own the line.
///
/// # Errors
/// [`SpeakersError::Database`].
pub async fn owning_call(
    pool: &PgPool,
    call_key: &str,
    at: Timestamp,
) -> Result<Option<Uuid>, SpeakersError> {
    let call_sources = vec![
        SourceKind::Meet.as_str(),
        SourceKind::SlackHuddle.as_str(),
    ];
    // An open call has no `ended_at`, so it holds every later time at distance zero.
    let call_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM (
           SELECT id, started_at, GREATEST(
             extract(epoch FROM started_at - $3::timestamptz),
             COALESCE(extract(epoch FROM $3::timestamptz - (call ->> 'ended_at')::timestamptz), 0),
             0)::float8 AS distance_s
           FROM calls WHERE source_kind = ANY($1) AND meeting_key = $2
         ) keyed
         WHERE distance_s <= $4 ORDER BY distance_s, started_at DESC LIMIT 1",
    )
    .bind(call_sources)
    .bind(call_key)
    .bind(at.to_string())
    .bind(CALL_EDGE_SLACK_S)
    .fetch_optional(pool)
    .await?;
    Ok(call_id)
}

fn diarization_of(line: CallAudioLine) -> Option<(Timestamp, Diarization)> {
    match line {
        CallAudioLine::Diarization {
            at, turns, voices, ..
        } => Some((at, Diarization { turns, voices })),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => None,
    }
}
