//! The log line for each outcome of a transcript rerun check on a stored call audio line.

use lifefs_core::ClosedSet;
use lifefs_store::call_audio::TranscriptRerun;

use super::RerunCause;
use crate::store_port::NewObservation;

pub(super) fn log_rerun(observation: &NewObservation, rerun: TranscriptRerun, cause: RerunCause) {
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
