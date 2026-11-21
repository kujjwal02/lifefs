//! The call's speakers, read once for the transcribe step: the window merge splits each
//! capture's remote speech by that capture's turns, the call's speaker rows are written from its
//! naming line, and the remote speech lines no caption speaker names get their names here, after
//! the echo judge read the merge. A call with no diarization keeps its transcript as it is.

use std::collections::BTreeMap;

use lifefs_agents::AgentRunner;
use lifefs_core::{FailureKind, MeetingId, SpeakerNaming, Transcript};
use lifefs_speakers::SpeakersError;
use lifefs_speakers::align::{CallSpeakers, SpeakersOfCall};
use lifefs_speakers::intake::sync_call;
use lifefs_speakers::suggest::{SampledLine, SpeakerLines, suggest_names};
use lifefs_store::Store;
use lifefs_store::call_audio::call_of_meeting;
use tokio::time::Instant;

use crate::fault::StepFault;
use crate::windows::{LineOrigin, Merged, RemoteNaming};

/// The speakers of the meeting's call. `None` for a meeting with no call, a call with no
/// `capture_started` line, one the desktop sent no diarization for, or a pinned call whose
/// pinned line moved away.
pub(crate) async fn call_speakers(
    store: &Store,
    meeting: MeetingId,
) -> Result<Option<CallSpeakers>, StepFault> {
    let Some(call) = call_of_meeting(store, meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(None);
    };
    match CallSpeakers::for_call(store.pool(), call)
        .await
        .map_err(|error| speakers_fault(&error))?
    {
        SpeakersOfCall::Numbered(speakers) => Ok(Some(speakers)),
        SpeakersOfCall::PinnedLineGone(pinned) => {
            // Decision 98 keeps the confirmed numbers off any other line, so the transcript
            // goes unnumbered; this warning is the trace of why.
            tracing::warn!(
                call.id = %call,
                observation.id = %pinned,
                "the call's pinned naming line moved to another call; remote lines stay unnumbered"
            );
            Ok(None)
        }
        SpeakersOfCall::NoNumbering => Ok(None),
    }
}

/// Writes the speaker rows of the meeting's call from the lines it owns now, before the merge
/// reads them. A call book write or a capture edge can move a diarization line to another call
/// after the intake wrote the rows, and it queues this step for both calls, so the step that
/// reads the rows writes them.
///
/// # Errors
/// A transient fault when the write fails; the job retries.
pub(crate) async fn sync_speakers(store: &Store, meeting: MeetingId) -> Result<(), StepFault> {
    let Some(call) = call_of_meeting(store, meeting)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        return Ok(());
    };
    sync_call(store.pool(), call)
        .await
        .map_err(|error| speakers_fault(&error))
}

/// The merged transcript with each remote line no caption speaker named given its speaker's
/// name, else `Speaker N` from its number, and the transcript's speaker naming to match: `Real`
/// when every such line has a name, `Diarized` when one keeps a number only, `MeVsThem` when one
/// has neither.
pub(crate) fn labelled(merged: Merged, speakers: Option<&CallSpeakers>) -> Transcript {
    let Merged {
        mut transcript,
        origins,
        ..
    } = merged;
    let mut naming: Option<SpeakerNaming> = None;
    for (segment, origin) in transcript.segments.iter_mut().zip(&origins) {
        match origin {
            LineOrigin::RemoteSpeech(RemoteNaming::Unnamed) => {}
            LineOrigin::Caption
            | LineOrigin::MicSpeech
            | LineOrigin::RemoteSpeech(RemoteNaming::Captioned) => continue,
        }
        let Some(number) = segment.speaker_number else {
            // A line with no number names nobody, the least a naming can say.
            naming = Some(SpeakerNaming::MeVsThem);
            continue;
        };
        let name = speakers.and_then(|speakers| speakers.name(number));
        let line_naming = if let Some(name) = name {
            name.clone_into(&mut segment.speaker);
            SpeakerNaming::Real
        } else {
            // Numbered from one as the speakers panel prints them.
            segment.speaker = format!("Speaker {}", u16::from(number) + 1);
            SpeakerNaming::Diarized
        };
        naming = Some(naming.map_or(line_naming, |worst| least_named(worst, line_naming)));
    }
    if let Some(naming) = naming {
        transcript.speaker_naming = naming;
    }
    transcript
}

/// The most lines of one speaker the name suggestion reads, spread over the call.
const MAX_SAMPLED_LINES: usize = 32;

/// Asks the runner to name the call's speakers nobody named, from `transcript`, the kept
/// transcript the extraction read. `invitees` are the calendar's names. The extract step calls
/// this after a model run, so a reused extraction asks nothing again. The model call ends by
/// `deadline`, the extraction's, so the step keeps inside its lease. A failure is logged by its
/// kind and never fails the step: the note stands without the suggestions.
pub(crate) async fn suggest_speaker_names(
    store: &Store,
    meeting: MeetingId,
    runner: &impl AgentRunner,
    transcript: &Transcript,
    invitees: &[String],
    deadline: Instant,
) {
    let call = match call_of_meeting(store, meeting).await {
        Ok(Some(call)) => call,
        Ok(None) => return,
        Err(_) => return log_suggestion_failed(meeting, "store_failed"),
    };
    let lines = sampled_lines(transcript);
    if lines.is_empty() {
        return;
    }
    let mut known_names: Vec<String> = invitees.to_vec();
    for attendee in transcript
        .attendees
        .iter()
        .filter(|attendee| !attendee.is_self)
    {
        if !known_names.contains(&attendee.name) {
            known_names.push(attendee.name.clone());
        }
    }
    if let Err(error) = suggest_names(
        store.pool(),
        runner,
        call.as_uuid(),
        &lines,
        &known_names,
        deadline,
    )
    .await
    {
        log_suggestion_failed(meeting, error.code());
    }
}

/// Up to [`MAX_SAMPLED_LINES`] lines per speaker number, evenly spread, each with its position
/// in the transcript as its seq.
fn sampled_lines(transcript: &Transcript) -> Vec<SpeakerLines> {
    let mut by_speaker: BTreeMap<u8, Vec<SampledLine>> = BTreeMap::new();
    for (index, segment) in transcript.segments.iter().enumerate() {
        let (Some(speaker), Ok(seq)) = (segment.speaker_number, u32::try_from(index)) else {
            continue;
        };
        by_speaker.entry(speaker).or_default().push(SampledLine {
            seq,
            text: segment.text.clone(),
        });
    }
    by_speaker
        .into_iter()
        .map(|(speaker, lines)| {
            let count = lines.len();
            let lines = if count <= MAX_SAMPLED_LINES {
                lines
            } else {
                (0..MAX_SAMPLED_LINES)
                    .filter_map(|slot| lines.get(slot * count / MAX_SAMPLED_LINES).cloned())
                    .collect()
            };
            SpeakerLines { speaker, lines }
        })
        .collect()
}

fn log_suggestion_failed(meeting: MeetingId, kind: &'static str) {
    tracing::warn!(
        meeting.id = %meeting,
        error.kind = kind,
        "speaker name suggestion failed; the note stands without it"
    );
}

/// Of two namings, the one that names fewer speakers.
const fn least_named(first: SpeakerNaming, second: SpeakerNaming) -> SpeakerNaming {
    match (first, second) {
        (SpeakerNaming::MeVsThem, _) | (_, SpeakerNaming::MeVsThem) => SpeakerNaming::MeVsThem,
        (SpeakerNaming::Diarized, _) | (_, SpeakerNaming::Diarized) => SpeakerNaming::Diarized,
        (SpeakerNaming::Real, SpeakerNaming::Real) => SpeakerNaming::Real,
    }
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
        | SpeakersError::NamingLineChanged { .. }
        | SpeakersError::Stored(_)
        | SpeakersError::AgentFailed => {
            StepFault::needs_code_fix("speaker labels: stored speakers do not read".to_owned())
        }
    }
}
