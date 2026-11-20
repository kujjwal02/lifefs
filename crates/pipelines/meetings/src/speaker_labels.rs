//! The call's speaker turns, read once for the transcribe step: the window merge splits remote
//! speech by them, the call's speaker rows are written from them, and the remote speech lines
//! no caption speaker names get their names here.
//!
//! A turn counts milliseconds from the capture's first sample and a transcript line counts
//! seconds from the transcript's start, so each line is moved onto the capture's clock before
//! the turns are asked. A call with no diarization keeps its transcript as it is.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallId, CallKey, FailureKind, MeetingId, Transcript};
use lifefs_speakers::SpeakersError;
use lifefs_speakers::align::RemoteLineLabels;
use lifefs_speakers::intake::on_diarization_line;
use lifefs_store::Store;
use lifefs_store::call_audio::{call_of_meeting, capture_started_at, diarization_lines};

use crate::fault::StepFault;
use crate::windows::{CallTurns, UNNAMED_SPEAKER, capture_ms};

/// A meeting's call with the speaker turns of its newest diarization, and that line's key and
/// time.
pub(crate) struct Diarized {
    call: CallId,
    call_key: CallKey,
    said_at: Timestamp,
    turns: CallTurns,
}

impl Diarized {
    pub(crate) fn turns(&self) -> &CallTurns {
        &self.turns
    }
}

/// The speaker turns of the meeting's call. `None` for a meeting with no call, a call with no
/// `capture_started` line, or one the desktop sent no diarization for. The newest received
/// line wins, as in the speakers pipeline, so the numbers on the lines and their names come
/// from one diarization.
pub(crate) async fn diarized(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<Diarized>, StepFault> {
    let Some(call) = call_of_meeting(store, meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(None);
    };
    let Some(capture_started_at) = capture_started_at(store, call)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(None);
    };
    let mut connection = store
        .pool()
        .acquire()
        .await
        .map_err(|error| StepFault::store(&lifefs_store::Error::from(error)))?;
    let lines = diarization_lines(&mut connection, call)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let newest = lines.into_iter().find_map(|line| match line {
        CallAudioLine::Diarization {
            call_key,
            at,
            turns,
            ..
        } => Some((call_key, at, turns)),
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
    });
    Ok(newest.map(|(call_key, said_at, turns)| Diarized {
        call,
        call_key,
        said_at,
        turns: CallTurns {
            capture_started_at,
            turns,
        },
    }))
}

/// Writes the call's speaker rows from its newest diarization line again before the labels read
/// them. A capture edge can move a diarization line to another call after the intake wrote the
/// rows, and the edge's retry asks for nothing, so the step that reads the rows writes them. The
/// write is the intake's own, from the newest line, so a call whose rows are current gets the
/// same rows.
///
/// # Errors
/// A transient fault when the write fails; the job retries.
pub(crate) async fn sync_speakers(
    store: &Store,
    diarized: Option<&Diarized>,
) -> Result<(), StepFault> {
    let Some(diarized) = diarized else {
        return Ok(());
    };
    on_diarization_line(store.pool(), &diarized.call_key, diarized.said_at)
        .await
        .map(|_intake| ())
        .map_err(|error| speakers_fault(&error))
}

/// The transcript with each remote line no caption speaker named given its speaker's label.
pub(crate) async fn labelled(
    store: &Store,
    diarized: Option<&Diarized>,
    mut transcript: Transcript,
) -> Result<Transcript, StepFault> {
    let Some(diarized) = diarized else {
        return Ok(transcript);
    };
    let Some(labels) = RemoteLineLabels::for_call(store.pool(), diarized.call.as_uuid())
        .await
        .map_err(|error| speakers_fault(&error))?
    else {
        return Ok(transcript);
    };
    let transcript_started_at = transcript.started_at;
    let capture_started_at = diarized.turns.capture_started_at;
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
