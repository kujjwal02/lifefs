//! A call's speaker turns and voice vectors, read from its stored `Diarization` call audio
//! lines. The lines are observations and the only place a call's own vectors live. Each line
//! covers one capture; the naming line (`lifefs_store::call_audio::naming_line`) numbers the
//! call's speakers.
//!
//! A call audio line is tied to its call by a rule, not a row. `lifefs_store::call_audio` holds
//! that rule, and every read here goes through it.

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallAudioLine, CallId};
use lifefs_store::call_audio::{CallAudioInput, capture_started_at_in, naming_line, naming_pin_in};
use sqlx::PgPool;
use uuid::Uuid;

use crate::SpeakersError;

/// The turns and voices of one diarization line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Diarization {
    pub turns: Vec<SpeakerTurn>,
    pub voices: Vec<VoiceEmbedding>,
}

/// One capture's diarization, with the moment its turn times count from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CaptureDiarization {
    /// The closed capture that holds the line, as the store places it. `None` when no closed
    /// capture holds it; the call's windows with no capture pair with it.
    pub capture_started_at: Option<Timestamp>,
    /// The first sample of the line's capture: its own start, else the call's first capture
    /// start.
    pub clock_started_at: Timestamp,
    pub diarization: Diarization,
}

/// Every diarization line of a call, one per capture, with the naming line first. Empty for a
/// call with no line, or no `capture_started` line to set a clock.
pub(crate) struct CallDiarizations {
    pub captures: Vec<CaptureDiarization>,
}

impl CallDiarizations {
    pub(crate) fn naming(&self) -> Option<&CaptureDiarization> {
        self.captures.first()
    }
}

/// The diarization of each capture of the call. Of two lines of one capture, the newest
/// received counts.
///
/// # Errors
/// [`SpeakersError::Stored`] for a call that does not exist, a stored body that is no call audio
/// line, or a failed read.
pub(crate) async fn of_call(
    pool: &PgPool,
    call: CallId,
) -> Result<CallDiarizations, SpeakersError> {
    let mut connection = pool.acquire().await?;
    let pin = naming_pin_in(&mut connection, call).await?;
    let lines = lifefs_store::call_audio::diarization_lines(&mut connection, call).await?;
    let Some(first_capture_at) = capture_started_at_in(&mut connection, call).await? else {
        return Ok(CallDiarizations {
            captures: Vec::new(),
        });
    };
    let naming = naming_line(&lines, pin).map(|input| input.observation);
    let mut ordered: Vec<&CallAudioInput> = lines.iter().collect();
    // Stable: the rest stay newest first behind the naming line.
    ordered.sort_by_key(|input| Some(input.observation) != naming);
    let mut captures: Vec<CaptureDiarization> = Vec::new();
    for input in ordered {
        let Some(diarization) = diarization_of(input.line.clone()) else {
            continue;
        };
        if captures
            .iter()
            .any(|known| known.capture_started_at == input.capture_started_at)
        {
            continue;
        }
        captures.push(CaptureDiarization {
            capture_started_at: input.capture_started_at,
            clock_started_at: input.capture_started_at.unwrap_or(first_capture_at),
            diarization,
        });
    }
    Ok(CallDiarizations { captures })
}

/// The call's naming line. `None` when the desktop sent none yet.
///
/// # Errors
/// As [`of_call`].
pub(crate) async fn for_call(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<Option<Diarization>, SpeakersError> {
    let call = CallId::from_uuid(call_id);
    let mut connection = pool.acquire().await?;
    let pin = naming_pin_in(&mut connection, call).await?;
    let lines = lifefs_store::call_audio::diarization_lines(&mut connection, call).await?;
    Ok(naming_line(&lines, pin).and_then(|input| diarization_of(input.line.clone())))
}

/// The voice vector of one speaker of the call, from its naming line.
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
