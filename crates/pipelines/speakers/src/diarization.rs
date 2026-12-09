//! A call's speaker turns and voice vectors, read from its stored `Diarization` call audio
//! lines. The lines are observations and the only place a call's own vectors live. Each line
//! covers one capture; the naming line (`lifefs_store::call_audio::DiarizationLines::naming`)
//! numbers the call's speakers.
//!
//! A call audio line is tied to its call by a rule, not a row. `lifefs_store::call_audio` holds
//! that rule, and every read here goes through it.

use jiff::Timestamp;
use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};
use lifefs_core::{CallAudioLine, CallId, ObservationId};
use lifefs_store::call_audio::{CallAudioInput, Naming, capture_started_at_in, diarization_lines};
use sqlx::{PgConnection, PgPool};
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

/// A call's diarization lines, one per capture, as the call's speakers read them.
pub(crate) enum CallDiarizations {
    /// The naming line's capture, then each other capture's line.
    Numbered {
        naming: CaptureDiarization,
        others: Vec<CaptureDiarization>,
    },
    /// The call is pinned and its pinned line moved to another call (decision 98).
    PinnedLineGone(ObservationId),
    /// No diarization line yet, or no `capture_started` line to set a clock.
    NoNumbering,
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
    let lines = diarization_lines(&mut connection, call).await?;
    let naming = match lines.naming() {
        Naming::Line(input) => input.observation,
        Naming::PinnedLineGone(pinned) => return Ok(CallDiarizations::PinnedLineGone(pinned)),
        Naming::NoLine => return Ok(CallDiarizations::NoNumbering),
    };
    let Some(first_capture_at) = capture_started_at_in(&mut connection, call).await? else {
        return Ok(CallDiarizations::NoNumbering);
    };
    let mut ordered: Vec<&CallAudioInput> = lines.lines().iter().collect();
    // Stable: the rest stay newest first behind the naming line.
    ordered.sort_by_key(|input| input.observation != naming);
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
    let mut captures = captures.into_iter();
    Ok(match captures.next() {
        Some(naming) => CallDiarizations::Numbered {
            naming,
            others: captures.collect(),
        },
        None => CallDiarizations::NoNumbering,
    })
}

/// The call's naming line. `None` when the desktop sent none yet, or the call's pinned line
/// moved to another call.
///
/// # Errors
/// As [`of_call`].
pub(crate) async fn for_call(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<Option<Diarization>, SpeakersError> {
    let mut connection = pool.acquire().await?;
    for_call_in(&mut connection, call_id).await
}

/// [`for_call`] on the caller's connection, such as a transaction that pinned the line.
///
/// # Errors
/// As [`of_call`].
pub(crate) async fn for_call_in(
    connection: &mut PgConnection,
    call_id: Uuid,
) -> Result<Option<Diarization>, SpeakersError> {
    let lines = diarization_lines(connection, CallId::from_uuid(call_id)).await?;
    Ok(match lines.naming() {
        Naming::Line(input) => diarization_of(input.line.clone()),
        Naming::PinnedLineGone(_) | Naming::NoLine => None,
    })
}

/// The observation of the call's naming line, the one its speaker numbers come from. `None`
/// when the call has no diarization line or its pinned line moved away.
///
/// # Errors
/// As [`of_call`].
pub async fn naming_line_of(
    pool: &PgPool,
    call_id: Uuid,
) -> Result<Option<ObservationId>, SpeakersError> {
    let mut connection = pool.acquire().await?;
    Ok(
        diarization_lines(&mut connection, CallId::from_uuid(call_id))
            .await?
            .naming_observation(),
    )
}

/// The voice vector of one speaker of the call, from its naming line, on the caller's
/// connection.
///
/// # Errors
/// [`SpeakersError::NoVoiceForSpeaker`] when the call has no naming line or the line has no
/// vector for the speaker, and as [`for_call`].
pub(crate) async fn voice_for_speaker_in(
    connection: &mut PgConnection,
    call_id: Uuid,
    speaker: u8,
) -> Result<(VoiceEmbedding, Diarization), SpeakersError> {
    let diarization = for_call_in(connection, call_id)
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
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => None,
    }
}
