//! The intake of `call-audio` observations: what the desktop reports about a call's recording.
//! The body must be a [`CallAudioLine`] whose call key and id match the upload's `stream_key`
//! and `external_id`. The store keeps the line and decides which call it belongs to
//! (`lifefs_store::call_audio` has the rule and the lifecycle of a line). Audio opens no call
//! and moves none. A source pause never reaches here: the desktop records audio only for a call
//! it admitted at its start (decision 72).

use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, ClosedSet, DriveFileId};
use lifefs_speakers::intake::DiarizationIntake;
use lifefs_store::call_audio::{AudioLineWrite, TranscriptRerun};

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;
use crate::store_port::{NewObservation, ObservationWrite};

/// How far past the server's clock a report's `reported_at` may be. The Mac's clock may run
/// ahead, but the store shows the newest report by `reported_at`, so a time far ahead would hide
/// every later real report.
const MAX_REPORT_CLOCK_SKEW: Duration = Duration::from_hours(24);

/// Why a rerun was asked for, for the log.
#[derive(Debug, Clone, Copy)]
enum RerunCause {
    TranscriptsComplete,
    /// A `language_check_complete` line, or a `not_english` window line that came after it.
    LanguageChecked,
    SpeakersWritten,
    CaptureClosed,
}

/// Checks the body and stores the line. A new `transcripts_complete` line queues its meeting's
/// transcribe step again, so does a `language_check_complete` line after `not_english` windows,
/// and so does a capture edge for each call it moved lines to or from.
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
    let speakers = write_speakers(app, &line, &write).await?;
    let (rerun, cause) = rerun_after_speakers(app, &line, &write, speakers).await?;
    if let Some(cause) = cause {
        log_rerun(observation, rerun, cause);
    }
    crate::media::log_line_change(write.media);
    Ok(write.observation)
}

/// The rerun of a diarization line is queued here, after the call's speaker rows and voice
/// matches are written, so the transcribe step reads them. A retry queues it too: the first try
/// may have failed between the write and the queue. A line with no turns queues nothing.
async fn rerun_after_speakers(
    app: &AppState,
    line: &CallAudioLine,
    write: &AudioLineWrite,
    speakers: Option<DiarizationIntake>,
) -> Result<(TranscriptRerun, Option<RerunCause>), ApiError> {
    let call_id = match speakers {
        Some(DiarizationIntake::SpeakersWritten { call_id }) => call_id,
        Some(DiarizationIntake::NoCall) => {
            return Ok((TranscriptRerun::NoCall, Some(RerunCause::SpeakersWritten)));
        }
        None => return Ok((write.rerun, line_cause(line))),
    };
    if has_no_turns(line) {
        return Ok((TranscriptRerun::NotDue, Some(RerunCause::SpeakersWritten)));
    }
    let rerun = lifefs_store::call_audio::rerun_transcript_of_call(
        &app.speaker_store,
        CallId::from_uuid(call_id),
    )
    .await
    .map_err(|_| {
        store_unavailable("the meeting's transcribe step could not be queued; send the line again.")
    })?;
    Ok((rerun, Some(RerunCause::SpeakersWritten)))
}

/// Why the store's own write can ask for a rerun. `None` for a line whose write never asks.
const fn line_cause(line: &CallAudioLine) -> Option<RerunCause> {
    match line {
        CallAudioLine::CaptureStarted { .. } | CallAudioLine::CaptureEnded { .. } => {
            Some(RerunCause::CaptureClosed)
        }
        CallAudioLine::TranscriptsComplete { .. } => Some(RerunCause::TranscriptsComplete),
        CallAudioLine::LanguageCheckComplete { .. } | CallAudioLine::TranscriptWindow { .. } => {
            Some(RerunCause::LanguageChecked)
        }
        CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => None,
    }
}

/// A diarization line gives its call its speaker rows and voice matches, from the call's naming
/// line, so a retried or conflicting upload never writes from its own voices. It runs on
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
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => Ok(None),
    }
}

const fn has_no_turns(line: &CallAudioLine) -> bool {
    match line {
        CallAudioLine::Diarization { turns, .. } => turns.is_empty(),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => false,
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
                "body field `payload.{}` is not a call audio line. `payload.type` is one of {}.",
                error.path(),
                CallAudioLine::TYPES.join(", ")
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
    checked_drive_folder_id(&line)?;
    checked_reported_at(&line, Timestamp::now())?;
    Ok(line)
}

/// A report line whose `reported_at` is more than [`MAX_REPORT_CLOCK_SKEW`] after `now` is
/// refused with a 422, so it cannot stay the newest report of its record.
fn checked_reported_at(line: &CallAudioLine, now: Timestamp) -> Result<(), ApiError> {
    let reported_at = match line {
        CallAudioLine::MediaPurged {
            reported_at: Some(reported_at),
            ..
        }
        | CallAudioLine::MediaPurgeKept { reported_at, .. }
        | CallAudioLine::MediaRestored { reported_at, .. }
        | CallAudioLine::MediaErased { reported_at, .. }
        | CallAudioLine::MediaFragments { reported_at, .. } => *reported_at,
        CallAudioLine::MediaPurged {
            reported_at: None, ..
        }
        | CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaArchived { .. } => return Ok(()),
    };
    let latest_allowed = now
        .checked_add(MAX_REPORT_CLOCK_SKEW)
        .unwrap_or(Timestamp::MAX);
    if reported_at > latest_allowed {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "body field `payload.reported_at` must be at most 24 h after the server's clock.",
        ));
    }
    Ok(())
}

/// An archive line whose folder id is no Drive id can never move its record, so it is refused
/// before the write and the desktop sees a 422. The line type keeps the id as text so that a
/// line stored before this check still reads.
fn checked_drive_folder_id(line: &CallAudioLine) -> Result<(), ApiError> {
    let drive_folder_id = match line {
        CallAudioLine::MediaArchived {
            drive_folder_id, ..
        } => drive_folder_id,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => return Ok(()),
    };
    DriveFileId::parse(drive_folder_id)
        .map(|_| ())
        .map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidParams,
                "body field `payload.drive_folder_id` must be a Drive id: letters, digits, `-` \
                 and `_` only.",
            )
        })
}

/// A diarization line that can never be used is refused before the write, so the desktop gets
/// a 422 and stops sending it.
fn checked_diarization(line: &CallAudioLine) -> Result<(), ApiError> {
    let (stem, turns, voices) = match line {
        CallAudioLine::Diarization {
            stem,
            turns,
            voices,
            ..
        } => (*stem, turns, voices),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. } => return Ok(()),
    };
    lifefs_speakers::intake::checked_diarization(stem, turns, voices).map_err(|refusal| {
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
            RerunCause::TranscriptsComplete
            | RerunCause::LanguageChecked
            | RerunCause::SpeakersWritten
            | RerunCause::CaptureClosed,
        ) => {}
        (TranscriptRerun::Queued, RerunCause::TranscriptsComplete) => {
            log_complete_and_queued(source);
        }
        (TranscriptRerun::Queued, RerunCause::LanguageChecked) => {
            log_language_checked_and_queued(source);
        }
        (TranscriptRerun::Queued, RerunCause::SpeakersWritten) => log_speakers_and_queued(source),
        (TranscriptRerun::Queued, RerunCause::CaptureClosed) => log_capture_and_queued(source),
        (
            TranscriptRerun::Held,
            RerunCause::TranscriptsComplete
            | RerunCause::LanguageChecked
            | RerunCause::SpeakersWritten
            | RerunCause::CaptureClosed,
        ) => log_rerun_for_held_meeting(source),
        (
            TranscriptRerun::CallOpen,
            RerunCause::TranscriptsComplete
            | RerunCause::LanguageChecked
            | RerunCause::SpeakersWritten
            | RerunCause::CaptureClosed,
        ) => log_line_in_open_call(source),
        (
            TranscriptRerun::NoCall,
            RerunCause::TranscriptsComplete
            | RerunCause::LanguageChecked
            | RerunCause::SpeakersWritten
            | RerunCause::CaptureClosed,
        ) => log_line_without_call(source),
    }
}

fn log_complete_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "speech transcripts are complete; queued the meeting's transcribe step again"
    );
}

fn log_language_checked_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "the spoken-language check heard windows not in English; queued the meeting's transcribe \
         step again"
    );
}

fn log_capture_and_queued(source: &str) {
    tracing::info!(
        source.kind = source,
        "a closed capture moved call audio lines; queued the transcribe step of its calls again"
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
