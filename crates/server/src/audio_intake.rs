//! The intake of `call-audio` observations: what the desktop reports about a call's recording.
//! The body must be a [`CallAudioLine`] whose call key and id match the upload's `stream_key`
//! and `external_id`. The store keeps the line and decides which call it belongs to
//! (`lifefs_store::call_audio` has the rule and the lifecycle of a line). Audio opens no call
//! and moves none.

use lifefs_core::{CallAudioLine, CallId, ClosedSet};
use lifefs_speakers::intake::DiarizationIntake;
use lifefs_store::call_audio::TranscriptRerun;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;
use crate::store_port::{NewObservation, ObservationWrite};

/// Checks the body and stores the line. A new `transcripts_complete` line queues its meeting's
/// transcribe step again.
///
/// # Errors
/// `InvalidParams` when the body is no call audio line or disagrees with the upload's keys, and
/// the store's failures as [`call_failure`] maps them.
pub async fn put_call_audio(
    app: &AppState,
    observation: &NewObservation,
) -> Result<ObservationWrite, ApiError> {
    let line = checked_line(observation)?;
    let write = app
        .calls
        .put_call_audio(observation, &line)
        .await
        .map_err(call_failure)?;
    let speakers = write_speakers(app, &line).await?;
    let rerun = rerun_after_speakers(app, write.observation, write.rerun, speakers).await?;
    log_rerun(observation, rerun);
    crate::media::log_line_change(write.media);
    Ok(write.observation)
}

/// A diarization line gives its call its speaker rows and voice matches. It runs on a repeated
/// upload too, so a failure here is healed by the desktop's retry of the same line.
/// The rerun of a new diarization line is queued here, after the call's speaker rows and voice
/// matches are written, so the transcribe step reads them. A repeated line queues nothing.
async fn rerun_after_speakers(
    app: &AppState,
    observation: ObservationWrite,
    line_rerun: TranscriptRerun,
    speakers: Option<DiarizationIntake>,
) -> Result<TranscriptRerun, ApiError> {
    let call_id = match (observation, speakers) {
        (ObservationWrite::Inserted(_), Some(DiarizationIntake::SpeakersWritten { call_id })) => {
            call_id
        }
        (ObservationWrite::Inserted(_), Some(DiarizationIntake::NoCall)) => {
            return Ok(TranscriptRerun::NoCall);
        }
        (ObservationWrite::Inserted(_), None)
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), Some(_) | None) => {
            return Ok(line_rerun);
        }
    };
    lifefs_store::call_audio::rerun_transcript_of_call(
        &app.speaker_store,
        CallId::from_uuid(call_id),
    )
    .await
    .map_err(|_| {
        ApiError::new(
            ErrorCode::Unavailable,
            "the meeting's transcribe step could not be queued; send the line again.",
        )
    })
}

/// `None` for a line that is no diarization.
async fn write_speakers(
    app: &AppState,
    line: &CallAudioLine,
) -> Result<Option<DiarizationIntake>, ApiError> {
    match line {
        CallAudioLine::Diarization {
            call_key,
            at,
            turns,
            voices,
        } => lifefs_speakers::intake::on_diarization_line(
            app.speaker_store.pool(),
            call_key.as_str(),
            *at,
            turns,
            voices,
        )
        .await
        .map(Some)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::Unavailable,
                "the call's speakers could not be written; send the line again.",
            )
        }),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => Ok(None),
    }
}

/// The body as a line. The error names the field and never quotes the body, which holds words.
fn checked_line(observation: &NewObservation) -> Result<CallAudioLine, ApiError> {
    let line: CallAudioLine = serde_path_to_error::deserialize(
        &mut serde_json::Deserializer::from_slice(&observation.raw),
    )
    .map_err(|error| {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!(
                "body field `payload.{}` is not a call audio line. `payload.type` is one of \
                 capture_started, capture_ended, transcript_window, transcripts_complete, \
                 media_finalized, diarization, media_archived, media_purged.",
                error.path()
            ),
        )
    })?;
    if line.call_key().as_str() != observation.stream_key {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "body field `stream_key` must equal `payload.call_key`.",
        ));
    }
    if line.external_id() != observation.external_id {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "path field `external_id` must be `<call_key>:<type>:<stem or ->:<n>`, as the \
             line's kind, stem and window give it.",
        ));
    }
    Ok(line)
}

fn log_rerun(observation: &NewObservation, rerun: TranscriptRerun) {
    let source = observation.source_kind.as_str();
    match rerun {
        TranscriptRerun::NotDue => {}
        TranscriptRerun::Queued => log_complete_and_queued(source),
        TranscriptRerun::Held => log_complete_for_held_meeting(source),
        TranscriptRerun::CallOpen => log_complete_in_open_call(source),
        TranscriptRerun::NoCall => log_complete_without_call(source),
    }
}

fn log_complete_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "speech transcripts are complete; queued the meeting's transcribe step again"
    );
}

fn log_complete_for_held_meeting(source: &str) {
    tracing::info!(
        source.kind = source,
        "speech transcripts are complete; the meeting is held, so nothing is queued"
    );
}

fn log_complete_in_open_call(source: &str) {
    tracing::info!(
        source.kind = source,
        "speech transcripts are complete before the call ended; its first transcribe reads them"
    );
}

fn log_complete_without_call(source: &str) {
    tracing::warn!(
        source.kind = source,
        error.kind = "call_audio_without_call",
        "speech transcripts are complete for a call key with no call; the lines wait for it"
    );
}
