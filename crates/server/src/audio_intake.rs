//! The intake of `call-audio` observations: what the desktop reports about a call's recording.
//! The body must be a [`CallAudioLine`] whose call key and id match the upload's `stream_key`
//! and `external_id`. The store keeps the line and decides which call it belongs to
//! (`lifefs_store::call_audio` has the rule and the lifecycle of a line). Audio opens no call
//! and moves none.
//!
//! Call audio follows the pause of its source (decision 61): a transcript window said while
//! the call's Meet or huddle source was paused is withheld, as decision 54's second gate. The
//! other lines carry no content of their own time: a diarization line is cut from samples the
//! capture's pause already kept out, and its time is the capture's end.

use lifefs_core::{CallAudioLine, CallId, ClosedSet};
use lifefs_speakers::intake::DiarizationIntake;
use lifefs_store::call_audio::{AudioLineWrite, TranscriptRerun};

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;
use crate::store_port::{NewObservation, ObservationWrite};

/// Why a rerun was asked for, for the log.
#[derive(Debug, Clone, Copy)]
enum RerunCause {
    TranscriptsComplete,
    SpeakersWritten,
}

/// Checks the body and stores the line. A new `transcripts_complete` line queues its meeting's
/// transcribe step again. `None` when the line was withheld for a pause.
///
/// # Errors
/// `InvalidParams` when the body is no call audio line or disagrees with the upload's keys, and
/// the store's failures as [`call_failure`] maps them.
pub async fn put_call_audio(
    app: &AppState,
    observation: &NewObservation,
) -> Result<Option<ObservationWrite>, ApiError> {
    let line = checked_line(observation)?;
    if is_withheld(app, &line).await? {
        tracing::info!(
            source.kind = observation.source_kind.as_str(),
            "withheld a transcript window said while its call's source was paused"
        );
        return Ok(None);
    }
    let write = app
        .calls
        .put_call_audio(observation, &line)
        .await
        .map_err(call_failure)?;
    let speakers = write_speakers(app, &line, &write).await?;
    let (rerun, cause) = rerun_after_speakers(app, &line, &write, speakers).await?;
    log_rerun(observation, rerun, cause);
    crate::media::log_line_change(write.media);
    Ok(Some(write.observation))
}

/// Whether the line is content said while a source that judges it was paused.
async fn is_withheld(app: &AppState, line: &CallAudioLine) -> Result<bool, ApiError> {
    let at = match line {
        CallAudioLine::TranscriptWindow {
            window_started_at, ..
        } => *window_started_at,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => return Ok(false),
    };
    let sources = lifefs_store::call_audio::pause_sources(&app.speaker_store, line.call_key(), at)
        .await
        .map_err(|_| {
            store_unavailable("the call's pause could not be read; send the line again.")
        })?;
    for source in sources.sources() {
        if app
            .calls
            .was_source_paused_at(*source, at)
            .await
            .map_err(call_failure)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The rerun of a diarization line is queued here, after the call's speaker rows and voice
/// matches are written, so the transcribe step reads them. A retry queues it too: the first try
/// may have failed between the write and the queue. A line with no turns queues nothing.
async fn rerun_after_speakers(
    app: &AppState,
    line: &CallAudioLine,
    write: &AudioLineWrite,
    speakers: Option<DiarizationIntake>,
) -> Result<(TranscriptRerun, RerunCause), ApiError> {
    let call_id = match speakers {
        Some(DiarizationIntake::SpeakersWritten { call_id }) => call_id,
        Some(DiarizationIntake::NoCall) => {
            return Ok((TranscriptRerun::NoCall, RerunCause::SpeakersWritten));
        }
        None => return Ok((write.rerun, RerunCause::TranscriptsComplete)),
    };
    if has_no_turns(line) {
        return Ok((TranscriptRerun::NotDue, RerunCause::SpeakersWritten));
    }
    let rerun = lifefs_store::call_audio::rerun_transcript_of_call(
        &app.speaker_store,
        CallId::from_uuid(call_id),
    )
    .await
    .map_err(|_| {
        store_unavailable("the meeting's transcribe step could not be queued; send the line again.")
    })?;
    Ok((rerun, RerunCause::SpeakersWritten))
}

/// A diarization line gives its call its speaker rows and voice matches, from the call's newest
/// stored line, so a retried or conflicting upload never writes from its own voices. It runs on
/// a repeated upload too, so a failure here is healed by the desktop's retry of the same line;
/// after a strip or a redaction that retry is a conflict, judged by the stored line's time.
/// `None` for a line that is no diarization.
async fn write_speakers(
    app: &AppState,
    line: &CallAudioLine,
    write: &AudioLineWrite,
) -> Result<Option<DiarizationIntake>, ApiError> {
    let stored;
    let line = match write.observation {
        ObservationWrite::Inserted(_) | ObservationWrite::Unchanged(_) => line,
        ObservationWrite::Conflict(observation) => {
            let Some(stored_line) =
                lifefs_store::call_audio::stored_line(&app.speaker_store, observation)
                    .await
                    .map_err(|_| {
                        store_unavailable("the stored line could not be read; send the line again.")
                    })?
            else {
                return Ok(None);
            };
            stored = stored_line;
            &stored
        }
    };
    match line {
        CallAudioLine::Diarization { call_key, at, .. } => {
            lifefs_speakers::intake::on_diarization_line(app.speaker_store.pool(), call_key, *at)
                .await
                .map(Some)
                .map_err(|_| {
                    store_unavailable(
                        "the call's speakers could not be written; send the line again.",
                    )
                })
        }
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => Ok(None),
    }
}

const fn has_no_turns(line: &CallAudioLine) -> bool {
    match line {
        CallAudioLine::Diarization { turns, .. } => turns.is_empty(),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => false,
    }
}

fn store_unavailable(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::Unavailable, message)
}

/// The body as a line. The error names the field and never quotes the body, which holds words
/// and voice vectors.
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
    checked_diarization(&line)?;
    Ok(line)
}

/// A diarization line that can never be used is refused before the write, so the desktop gets
/// a 422 and stops sending it.
fn checked_diarization(line: &CallAudioLine) -> Result<(), ApiError> {
    let (turns, voices) = match line {
        CallAudioLine::Diarization { turns, voices, .. } => (turns, voices),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. } => return Ok(()),
    };
    lifefs_speakers::intake::checked_diarization(turns, voices).map_err(|refusal| {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!("body field `payload.{}` {}.", refusal.field, refusal.reason),
        )
    })
}

fn log_rerun(observation: &NewObservation, rerun: TranscriptRerun, cause: RerunCause) {
    let source = observation.source_kind.as_str();
    match (rerun, cause) {
        (
            TranscriptRerun::NotDue,
            RerunCause::TranscriptsComplete | RerunCause::SpeakersWritten,
        ) => {}
        (TranscriptRerun::Queued, RerunCause::TranscriptsComplete) => {
            log_complete_and_queued(source);
        }
        (TranscriptRerun::Queued, RerunCause::SpeakersWritten) => log_speakers_and_queued(source),
        (TranscriptRerun::Held, RerunCause::TranscriptsComplete | RerunCause::SpeakersWritten) => {
            log_rerun_for_held_meeting(source);
        }
        (
            TranscriptRerun::CallOpen,
            RerunCause::TranscriptsComplete | RerunCause::SpeakersWritten,
        ) => log_line_in_open_call(source),
        (
            TranscriptRerun::NoCall,
            RerunCause::TranscriptsComplete | RerunCause::SpeakersWritten,
        ) => {
            log_line_without_call(source);
        }
    }
}

fn log_complete_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "speech transcripts are complete; queued the meeting's transcribe step again"
    );
}

fn log_speakers_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "the call's speakers are written; queued the meeting's transcribe step again"
    );
}

fn log_rerun_for_held_meeting(source: &str) {
    tracing::info!(
        source.kind = source,
        "a call audio line asked for a transcript rerun; the meeting is held, so nothing is queued"
    );
}

fn log_line_in_open_call(source: &str) {
    tracing::info!(
        source.kind = source,
        "a call audio line arrived before the call ended; its first transcribe reads it"
    );
}

fn log_line_without_call(source: &str) {
    tracing::warn!(
        source.kind = source,
        error.kind = "call_audio_without_call",
        "a call audio line has no call yet; the lines wait for it"
    );
}
