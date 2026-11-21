//! What the server does when a call's diarization arrives: the line is checked before it is
//! stored, then the call gets its speaker rows, and each voice is matched against the stored
//! voices. The vectors themselves stay in the stored `Diarization` line; nothing here writes one
//! to a table.

use std::collections::{BTreeSet, HashSet};

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallId, CallKey, Stem};
use lifefs_store::call_audio::pin_naming_line_in;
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
/// A [`LineRefusal`] for a line of the mic stem, more than [`MAX_VOICES`] voices or
/// [`MAX_TURNS`] turns, a turn that does not end after it starts, two voices of one speaker, or
/// a vector of the wrong length, not finite or with no direction.
pub fn checked_diarization(
    stem: Stem,
    turns: &[SpeakerTurn],
    voices: &[VoiceEmbedding],
) -> Result<(), LineRefusal> {
    let refuse = |field, reason| Err(LineRefusal { field, reason });
    match stem {
        // The mic holds the owner alone: a voice from it would enroll the owner as a stranger.
        Stem::Local => return refuse("stem", "must be remote: only the remote stem is diarised"),
        Stem::Remote => {}
    }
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

/// Writes the speakers of the call that owns a diarization line said at `at`, as [`sync_call`]
/// does. A retried or older line is the trigger only, so its own numbering never names a
/// speaker. The server's intake calls this after the line is stored.
///
/// # Errors
/// As [`sync_call`], and [`SpeakersError::Stored`] when the ownership read fails.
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
    sync_call(pool, call).await?;
    Ok(DiarizationIntake::SpeakersWritten {
        call_id: call.as_uuid(),
    })
}

/// Writes the speaker rows and voice matches of `call` from its naming line: the line the
/// speaker numbers, the labels and the redaction all read. The rows are derived from the stored
/// line, so a call whose rows are current gets the same rows. A call that owns no diarization
/// line keeps its rows: they hold the owner's confirmations and the voices stored from them,
/// which a forget reads. The transcribe step calls this, so a call that a line moved into, or
/// out of, writes its rows from the lines it owns now.
///
/// A call the owner confirmed a speaker of before pins existed pins its naming line here first,
/// so later lines never renumber it (decision 98).
///
/// # Errors
/// As [`diarization::for_call`] and [`on_diarization`].
pub async fn sync_call(pool: &PgPool, call: CallId) -> Result<(), SpeakersError> {
    pin_if_confirmed(pool, call).await?;
    let Some(naming) = diarization::for_call(pool, call.as_uuid()).await? else {
        return Ok(());
    };
    on_diarization(pool, call.as_uuid(), &naming.turns, &naming.voices).await
}

async fn pin_if_confirmed(pool: &PgPool, call: CallId) -> Result<(), SpeakersError> {
    let mut transaction = pool.begin().await?;
    let needs_pin: bool = sqlx::query_scalar(
        "select exists (select 1 from speakers where call_id = $1 and identity = 'confirmed') \
         and not exists (select 1 from call_naming_pins where call_id = $1)",
    )
    .bind(call.as_uuid())
    .fetch_one(&mut *transaction)
    .await?;
    if needs_pin {
        pin_naming_line_in(&mut transaction, call).await?;
    }
    transaction.commit().await?;
    Ok(())
}

/// Writes the speaker rows of a call that has a diarization but no speaker rows: its line
/// arrived before Meet or the huddle reader opened the call, so the intake found no call. The
/// call book reports the call a session joined, and the server calls this then. A call with
/// rows is left as it is, so a session's first line costs one read.
///
/// # Errors
/// As [`sync_call`].
pub async fn catch_up_call(pool: &PgPool, call_id: CallId) -> Result<(), SpeakersError> {
    let has_rows: bool =
        sqlx::query_scalar("select exists (select 1 from speakers where call_id = $1)")
            .bind(call_id.as_uuid())
            .fetch_one(pool)
            .await?;
    if has_rows {
        return Ok(());
    }
    sync_call(pool, call_id).await
}
