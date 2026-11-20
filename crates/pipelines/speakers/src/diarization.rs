//! A call's speaker turns and voice vectors, read from the stored `Diarization` call audio
//! line. The line is an observation and the only place a call's own vectors live.
//!
//! A call audio line is tied to its call by a rule, not a row. `lifefs_store::call_audio` holds
//! that rule, and every read here goes through it.

use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallAudioLine, CallId};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;

/// The turns and voices of one call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Diarization {
    pub turns: Vec<SpeakerTurn>,
    pub voices: Vec<VoiceEmbedding>,
}

/// The call's latest diarization: the newest received line the call owns. `None` when the
/// desktop sent none yet.
///
/// # Errors
/// [`SpeakersError::Stored`] for a call that does not exist, a stored body that is no call audio
/// line, or a failed read.
pub(crate) async fn for_call(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<Option<Diarization>, SpeakersError> {
    let mut connection = pool.acquire().await?;
    let lines =
        lifefs_store::call_audio::diarization_lines(&mut connection, CallId::from_uuid(call_id))
            .await?;
    Ok(lines.into_iter().find_map(diarization_of))
}

/// The voice vector of one speaker of the call.
///
/// # Errors
/// [`SpeakersError::NoVoiceForSpeaker`] when the call has no diarization or the diarization has
/// no vector for the speaker, and as [`for_call`].
pub(crate) async fn voice_for_speaker(
    pool: &PgPool,
    call_id: Uuid,
    speaker: u8,
) -> Result<(VoiceEmbedding, Diarization), SpeakersError> {
    let diarization = for_call(pool, call_id)
        .await?
        .ok_or(SpeakersError::NoVoiceForSpeaker { call_id, speaker })?;
    let voice = diarization
        .voices
        .iter()
        .find(|voice| voice.speaker == speaker)
        .cloned()
        .ok_or(SpeakersError::NoVoiceForSpeaker { call_id, speaker })?;
    Ok((voice, diarization))
}

fn diarization_of(line: CallAudioLine) -> Option<Diarization> {
    match line {
        CallAudioLine::Diarization { turns, voices, .. } => Some(Diarization { turns, voices }),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. } => None,
    }
}
