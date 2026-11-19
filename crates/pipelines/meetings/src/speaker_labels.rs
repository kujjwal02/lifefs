//! Names for the remote speech lines no caption speaker names, from the call's speaker turns.
//!
//! A turn counts milliseconds from the capture's first sample and a transcript line counts
//! seconds from the transcript's start, so each line is moved onto the capture's clock before
//! the turns are asked. A call with no diarization keeps its transcript as it is.

use jiff::Timestamp;
use lifefs_core::{FailureKind, MeetingId, Transcript};
use lifefs_speakers::SpeakersError;
use lifefs_speakers::align::RemoteLineLabels;
use lifefs_store::Store;
use lifefs_store::call_audio::{call_of_meeting, capture_started_at};

use crate::fault::StepFault;
use crate::windows::UNNAMED_SPEAKER;

pub(crate) async fn labelled(
    store: &Store,
    meeting: MeetingId,
    mut transcript: Transcript,
) -> Result<Transcript, StepFault> {
    let Some(call) = call_of_meeting(store, meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(transcript);
    };
    let Some(capture_started_at) = capture_started_at(store, call)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(transcript);
    };
    let Some(labels) = RemoteLineLabels::for_call(store.pool(), call.as_uuid())
        .await
        .map_err(|error| speakers_fault(&error))?
    else {
        return Ok(transcript);
    };
    let transcript_started_at = transcript.started_at;
    for segment in &mut transcript.segments {
        if segment.speaker != UNNAMED_SPEAKER {
            continue;
        }
        let start_ms = capture_ms(transcript_started_at, capture_started_at, segment.start_s);
        let end_ms = capture_ms(transcript_started_at, capture_started_at, segment.end_s);
        if let Some(label) = labels.label(start_ms, end_ms) {
            segment.speaker = label;
        }
    }
    Ok(transcript)
}

/// A transcript second as milliseconds from the capture's first sample. A moment before the
/// capture started is zero.
fn capture_ms(transcript_started_at: Timestamp, capture_started_at: Timestamp, second: f64) -> u32 {
    let transcript_offset_ms = transcript_started_at
        .duration_since(capture_started_at)
        .as_millis();
    let line_ms = jiff::SignedDuration::from_secs_f64(second.max(0.0)).as_millis();
    u32::try_from((transcript_offset_ms + line_ms).max(0)).unwrap_or(u32::MAX)
}

/// The fault for a speakers read. The text holds the error's kind only: a speakers error can
/// sit next to names and voice vectors.
fn speakers_fault(error: &SpeakersError) -> StepFault {
    match error {
        SpeakersError::Database(_) => StepFault::of_kind(
            FailureKind::Transient,
            "speaker labels: the database call failed".to_owned(),
        ),
        SpeakersError::NoDiarization { .. }
        | SpeakersError::UnknownSpeaker { .. }
        | SpeakersError::UnknownPerson { .. }
        | SpeakersError::NoVoiceForSpeaker { .. }
        | SpeakersError::WrongVectorLength { .. }
        | SpeakersError::Invalid { .. }
        | SpeakersError::Stored(_)
        | SpeakersError::AgentFailed => {
            StepFault::needs_code_fix("speaker labels: stored speakers do not read".to_owned())
        }
    }
}
