//! What the server does when a call's diarization arrives: the line is checked before it is
//! stored, then the call gets its speaker rows, and each voice is matched against the stored
//! voices. The vectors themselves stay in the stored `Diarization` line; nothing here writes one
//! to a table.

use std::collections::{BTreeSet, HashSet};

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallId, CallKey};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::{diarization, identify, speakers, voiceprint};

/// The most voices one line may carry. The desktop numbers speakers in a `u8`, and a meeting
/// with more speakers than this is beyond what the separation tells apart.
const MAX_VOICES: usize = 64;
/// The most turns one line may carry: a turn every 0.2 s for over five hours.
const MAX_TURNS: usize = 100_000;

/// What [`on_diarization_line`] did with a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiarizationIntake {
    /// No call owns the line yet. The line is stored and nothing else is written.
    NoCall,
    /// The call has its speaker rows and its voice matches.
    SpeakersWritten { call_id: Uuid },
}

/// Why a diarization line is refused at intake: the field and the rule it breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRefusal {
    pub field: &'static str,
    pub reason: &'static str,
}

/// Checks a diarization line before it is stored, so a line that can never be used is refused
/// once instead of failing after the write. The refusal names the field and the rule only.
///
/// # Errors
/// A [`LineRefusal`] for more than [`MAX_VOICES`] voices or [`MAX_TURNS`] turns, a turn that
/// does not end after it starts, two voices of one speaker, or a vector of the wrong length,
/// not finite or with no direction.
pub fn checked_diarization(
    turns: &[SpeakerTurn],
    voices: &[VoiceEmbedding],
) -> Result<(), LineRefusal> {
    let refuse = |field, reason| Err(LineRefusal { field, reason });
    if voices.len() > MAX_VOICES {
        return refuse("voices", "must hold at most 64 voices");
    }
    if turns.len() > MAX_TURNS {
        return refuse("turns", "must hold at most 100000 turns");
    }
    if turns.iter().any(|turn| turn.start_ms >= turn.end_ms) {
        return refuse("turns.end_ms", "must be later than start_ms");
    }
    let mut speakers_seen = HashSet::with_capacity(voices.len());
    if !voices
        .iter()
        .all(|voice| speakers_seen.insert(voice.speaker))
    {
        return refuse("voices.speaker", "must name each speaker once");
    }
    match voices.iter().find_map(voiceprint::vector_fault) {
        Some(reason) => refuse("voices.vector", reason),
        None => Ok(()),
    }
}

/// Writes the speaker rows of `call_id` and the voice matches.
///
/// # Errors
/// As [`speakers::ensure_speakers`] and [`identify::identify_call`].
pub(crate) async fn on_diarization(
    pool: &PgPool,
    call_id: Uuid,
    turns: &[SpeakerTurn],
    voices: &[VoiceEmbedding],
) -> Result<(), SpeakersError> {
    let speakers_heard: BTreeSet<u8> = turns
        .iter()
        .map(|turn| turn.speaker)
        .chain(voices.iter().map(|voice| voice.speaker))
        .collect();
    let speakers_heard: Vec<u8> = speakers_heard.into_iter().collect();
    speakers::ensure_speakers(pool, call_id, &speakers_heard).await?;
    identify::identify_call(pool, call_id, voices).await
}

/// Writes the speakers of the call that owns a diarization line said at `at`, from the call's
/// newest stored line: the line the speaker numbers, the assign and the redaction all read. A
/// retried or older line is the trigger only, so its own numbering never names a speaker. The
/// server's intake calls this after the line is stored.
///
/// # Errors
/// As [`on_diarization`] and [`diarization::for_call`], and [`SpeakersError::Stored`] when the
/// ownership read fails.
pub async fn on_diarization_line(
    pool: &PgPool,
    call_key: &CallKey,
    at: Timestamp,
) -> Result<DiarizationIntake, SpeakersError> {
    let mut connection = pool.acquire().await?;
    let owner = lifefs_store::call_audio::owning_call_in(&mut connection, call_key, at).await?;
    drop(connection);
    let Some(call) = owner else {
        return Ok(DiarizationIntake::NoCall);
    };
    let call_id = call.as_uuid();
    if let Some(newest) = diarization::for_call(pool, call_id).await? {
        on_diarization(pool, call_id, &newest.turns, &newest.voices).await?;
    }
    Ok(DiarizationIntake::SpeakersWritten { call_id })
}

/// Writes the speaker rows and voice matches of a call that has a diarization but no speaker
/// rows: its line arrived before Meet or the huddle reader opened the call, so the intake found
/// no call. The rows are derived from the stored line, so writing them later is the same write.
/// A call with rows, or with no diarization, is left as it is.
///
/// # Errors
/// As [`diarization::for_call`] and [`on_diarization`].
pub async fn catch_up_call(pool: &PgPool, call_id: CallId) -> Result<(), SpeakersError> {
    let has_rows: bool =
        sqlx::query_scalar("select exists (select 1 from speakers where call_id = $1)")
            .bind(call_id.as_uuid())
            .fetch_one(pool)
            .await?;
    if has_rows {
        return Ok(());
    }
    let Some(diarization) = diarization::for_call(pool, call_id.as_uuid()).await? else {
        return Ok(());
    };
    on_diarization(
        pool,
        call_id.as_uuid(),
        &diarization.turns,
        &diarization.voices,
    )
    .await
}
