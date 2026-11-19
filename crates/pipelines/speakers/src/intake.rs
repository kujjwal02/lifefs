//! What the server does when a call's diarization arrives: the call gets its speaker rows, and
//! each voice is matched against the stored voices. The vectors themselves stay in the stored
//! `Diarization` line; nothing here writes one to a table.

use std::collections::BTreeSet;

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;
use crate::{diarization, identify, speakers};

/// What [`on_diarization_line`] did with a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiarizationIntake {
    /// No call owns the line yet. The line is stored and nothing else is written.
    NoCall,
    /// The call has its speaker rows and its voice matches.
    SpeakersWritten { call_id: Uuid },
}

/// Writes the speaker rows of `call_id` and the voice matches.
///
/// # Errors
/// As [`speakers::ensure_speakers`] and [`identify::identify_call`].
pub async fn on_diarization(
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

/// [`on_diarization`] for a line as the intake holds it: a call key and the line's time. The
/// server's intake calls this after the line is stored.
///
/// # Errors
/// As [`on_diarization`] and [`diarization::owning_call`].
pub async fn on_diarization_line(
    pool: &PgPool,
    call_key: &str,
    at: Timestamp,
    turns: &[SpeakerTurn],
    voices: &[VoiceEmbedding],
) -> Result<DiarizationIntake, SpeakersError> {
    let Some(call_id) = diarization::owning_call(pool, call_key, at).await? else {
        return Ok(DiarizationIntake::NoCall);
    };
    on_diarization(pool, call_id, turns, voices).await?;
    Ok(DiarizationIntake::SpeakersWritten { call_id })
}
