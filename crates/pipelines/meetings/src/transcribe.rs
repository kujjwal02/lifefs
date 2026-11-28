//! Transcribe: parse the input's observations into a `Transcript` and store it with its
//! short-call verdict. The captions are merged with the call's speech-to-text lines, window by
//! window; a call with no speech lines stores its captions as they are. The merge reads the
//! owner's forced mark and the caption check's stored verdict. Mic lines a stored echo
//! judgement of the same merge muted are dropped; the echo pass job makes that judgement.

use lifefs_core::{
    ChainScope, ClosedSet as _, InputRevision, MeetingId, ObservationId, PipelineVersion,
    SourceKind, Transcript, TranscriptSha256,
};
use lifefs_settings::Settings;
use lifefs_store::call_audio::{CallAudioInput, rerun_transcript_of_meeting};
use lifefs_store::{InputObservation, NewTranscript, SpeechMark, Store, TranscriptVerdict};

use crate::caption_check;
use crate::coherence::CaptionReading;
use crate::echo;
use crate::fault::StepFault;
use crate::imported;
use crate::short_call::{self, MinHuddleLength};
use crate::speaker_labels;
use crate::windows::{self, CallJudgement, Merged, TranscriptMode};

/// What the transcribe step settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transcribed {
    /// The call is too short for a note.
    TooShort,
    /// The transcript is kept, and the revision `held` call audio or not.
    Kept { held: ChainScope },
}

pub(crate) async fn run(
    store: &Store,
    pipeline_version: &PipelineVersion,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
) -> Result<Transcribed, StepFault> {
    // Before the merge: it splits the remote speech by the speakers the rows number.
    speaker_labels::sync_speakers(store, meeting).await?;
    let RevisionMerge {
        source_kind,
        merged,
        speakers,
        audio_observations,
        unreadable_bodies,
    } = merge_of(store, meeting, revision).await?;
    let min_huddle_length = MinHuddleLength::of(settings);
    // A call already too short for a note gets no echo judgement; muting only shortens it.
    let merged = match short_call::judge(&merged.transcript, min_huddle_length) {
        TranscriptVerdict::Kept => echo::applied(store, meeting, merged, settings).await?,
        TranscriptVerdict::TooShort => merged,
    };
    let held = if audio_observations.is_empty() {
        ChainScope::EveryMeeting
    } else {
        ChainScope::MergedCallAudio
    };
    let transcript = speaker_labels::labelled(merged, speakers.as_ref());
    let new = new_transcript(
        meeting,
        revision,
        pipeline_version,
        &transcript,
        unreadable_bodies,
        min_huddle_length,
    )?;
    // Before the transcript: a failure between the two leaves no transcript without its audio
    // record, and the retry writes both.
    store
        .put_transcript_audio(meeting, revision, &audio_observations)
        .await
        .map_err(|error| StepFault::store(&error))?;
    store
        .put_transcript(&new)
        .await
        .map_err(|error| StepFault::store(&error))?;
    log_transcribed(source_kind, &new);
    Ok(match new.verdict {
        TranscriptVerdict::TooShort => Transcribed::TooShort,
        TranscriptVerdict::Kept => Transcribed::Kept { held },
    })
}

/// The echo pass job's body: judges the merge of `revision`, and queues a new revision when the
/// judgement mutes lines, so its transcribe step applies them.
///
/// # Errors
/// A store or parse fault, or the failed model call as its job failure kind.
pub(crate) async fn echo_pass(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
) -> Result<(), StepFault> {
    let RevisionMerge { merged, .. } = merge_of(store, meeting, revision).await?;
    match short_call::judge(&merged.transcript, MinHuddleLength::of(settings)) {
        TranscriptVerdict::TooShort => return Ok(()),
        TranscriptVerdict::Kept => {}
    }
    let outcome = echo::judged(store, meeting, &merged, settings).await?;
    if outcome.mutes_lines() {
        rerun_transcript_of_meeting(store, meeting)
            .await
            .map_err(|error| StepFault::store(&error))?;
    }
    Ok(())
}

/// What the merge of one revision read and made.
struct RevisionMerge {
    source_kind: SourceKind,
    merged: Merged,
    speakers: Option<lifefs_speakers::align::CallSpeakers>,
    audio_observations: Vec<ObservationId>,
    unreadable_bodies: usize,
}

/// What the merge of one revision reads.
pub(crate) struct RevisionInput {
    source_kind: SourceKind,
    pub captions: Transcript,
    unreadable_bodies: usize,
    pub audio_lines: Vec<CallAudioInput>,
    pub mode: TranscriptMode,
}

/// Parses the revision's captions and merges them with the call's audio lines. A pure merge of
/// stored observations, so the transcribe step and the echo pass get the same merge.
async fn merge_of(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<RevisionMerge, StepFault> {
    let RevisionInput {
        source_kind,
        captions,
        unreadable_bodies,
        audio_lines,
        mode,
    } = revision_input(store, meeting, revision).await?;
    let speakers = speaker_labels::call_speakers(store, meeting).await?;
    let reading = match mode {
        TranscriptMode::Merge => caption_check::stored_reading(store, meeting, &captions).await?,
        // The forced mark wins over any verdict.
        TranscriptMode::ForcedSpeech => CaptionReading::NotJudged,
    };
    let judgement = CallJudgement { mode, reading };
    let merged = windows::merged_transcript(&captions, &audio_lines, speakers.as_ref(), judgement);
    log_merged(merged.counts);
    Ok(RevisionMerge {
        source_kind,
        merged,
        speakers,
        audio_observations: audio_lines.iter().map(|input| input.observation).collect(),
        unreadable_bodies,
    })
}

/// The revision's parsed captions, the call's audio lines and the owner's forced mark.
pub(crate) async fn revision_input(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<RevisionInput, StepFault> {
    let observations = store
        .input_observations(meeting, revision)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let source_kind = match input_source_kind(&observations) {
        InputSourceKind::One(source_kind) => source_kind,
        InputSourceKind::Empty => {
            let what = format!("input revision {} has no observations", revision.as_i64());
            return Err(imported::missing_input(store, meeting, what).await);
        }
        InputSourceKind::Mixed => {
            return Err(StepFault::needs_code_fix(
                "the meeting input mixes source kinds".to_owned(),
            ));
        }
    };
    let bodies: Vec<&[u8]> = observations
        .iter()
        .map(|observation| observation.raw.as_slice())
        .collect();
    let Parsed {
        captions,
        unreadable_bodies,
    } = parse(source_kind, &bodies)?;
    let audio_lines = store
        .call_audio_input(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let speech_mark = store
        .speech_mark(meeting)
        .await
        .map_err(|error| StepFault::store(&error))?;
    let mode = match speech_mark {
        SpeechMark::Marked { .. } => TranscriptMode::ForcedSpeech,
        SpeechMark::Unmarked => TranscriptMode::Merge,
    };
    Ok(RevisionInput {
        source_kind,
        captions,
        unreadable_bodies,
        audio_lines,
        mode,
    })
}

/// The row for `transcript`, with its short-call verdict and its hash.
fn new_transcript(
    meeting: MeetingId,
    revision: InputRevision,
    pipeline_version: &PipelineVersion,
    transcript: &Transcript,
    unreadable_bodies: usize,
    min_huddle_length: MinHuddleLength,
) -> Result<NewTranscript, StepFault> {
    let transcript_json = serde_json::to_value(transcript)
        .map_err(|error| StepFault::needs_code_fix(format!("transcript json: {error}")))?;
    let transcript_sha256 = TranscriptSha256::of_json_text(&transcript_json.to_string());
    Ok(NewTranscript {
        meeting,
        input_revision: revision,
        pipeline_version: pipeline_version.clone(),
        verdict: short_call::judge(transcript, min_huddle_length),
        segment_count: u32::try_from(transcript.segments.len()).unwrap_or(u32::MAX),
        unreadable_bodies: u32::try_from(unreadable_bodies).unwrap_or(u32::MAX),
        duration_ms: transcript
            .duration()
            .as_millis()
            .try_into()
            .unwrap_or(i64::MAX),
        transcript_sha256,
        transcript: transcript_json,
    })
}

/// How many of an input revision's bodies this build's parser skips as unreadable. The parser
/// is chosen as the transcribe step chooses it, mixed-kinds check included. A parse that fails
/// as a whole reads none better than before, so it counts as the worst case. The deploy probe
/// calls this, so one function owns which parser reads a source.
#[must_use]
pub fn unreadable_count(observations: &[InputObservation]) -> u32 {
    let source_kind = match input_source_kind(observations) {
        InputSourceKind::One(source_kind) => source_kind,
        InputSourceKind::Empty | InputSourceKind::Mixed => return u32::MAX,
    };
    let bodies: Vec<&[u8]> = observations
        .iter()
        .map(|observation| observation.raw.as_slice())
        .collect();
    match parse(source_kind, &bodies) {
        Ok(parsed) => u32::try_from(parsed.unreadable_bodies).unwrap_or(u32::MAX),
        Err(_) => u32::MAX,
    }
}

/// The captions of one call and the bodies the parser skipped.
struct Parsed {
    captions: Transcript,
    unreadable_bodies: usize,
}

// A parse error names the body position and field, never content; it still stays out of logs
// because the reason can quote a value.
fn parse(source_kind: SourceKind, bodies: &[&[u8]]) -> Result<Parsed, StepFault> {
    match source_kind {
        SourceKind::Meet => lifefs_source_meet::parse(bodies)
            .map(|parsed| Parsed {
                captions: parsed.transcript,
                unreadable_bodies: parsed.unreadable_bodies,
            })
            .map_err(|error| StepFault::needs_code_fix(error.to_string())),
        SourceKind::SlackHuddle => lifefs_source_slack_huddle::parse(bodies)
            .map(|captions| Parsed {
                captions,
                unreadable_bodies: 0,
            })
            .map_err(|error| StepFault::needs_code_fix(error.to_string())),
        // A meeting belongs to the source that opened its call, never to call audio.
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            Err(StepFault::needs_code_fix(format!(
                "source kind {source_kind} has no transcript parser"
            )))
        }
    }
}

/// The source kinds of an input revision's observations. One parser reads one kind.
enum InputSourceKind {
    Empty,
    One(SourceKind),
    Mixed,
}

fn input_source_kind(observations: &[InputObservation]) -> InputSourceKind {
    let Some(first) = observations.first() else {
        return InputSourceKind::Empty;
    };
    let source_kind = first.source_kind;
    if observations
        .iter()
        .any(|observation| observation.source_kind != source_kind)
    {
        InputSourceKind::Mixed
    } else {
        InputSourceKind::One(source_kind)
    }
}

fn log_merged(counts: windows::MergeCounts) {
    tracing::info!(
        transcript.caption_lines = counts.caption_lines,
        transcript.speech_lines = counts.speech_lines,
        transcript.echo_words = counts.echo_words,
        transcript.unnamed_lines = counts.unnamed_lines,
        transcript.speech_windows = counts.speech.windows,
        transcript.speech_reason = counts
            .speech
            .first_reason
            .map(windows::SpeechReason::as_str),
        "caption and speech windows merged"
    );
}

fn log_transcribed(source_kind: SourceKind, new: &NewTranscript) {
    let outcome = match new.verdict {
        TranscriptVerdict::Kept => "kept",
        TranscriptVerdict::TooShort => "too_short",
    };
    if new.unreadable_bodies > 0 {
        log_with_unreadable_bodies(source_kind, new, outcome);
        return;
    }
    tracing::info!(
        source.kind = source_kind.as_str(),
        transcript.segments = new.segment_count,
        transcript.unreadable_bodies = new.unreadable_bodies,
        pipeline.outcome = outcome,
        "transcript stored"
    );
}

fn log_with_unreadable_bodies(source_kind: SourceKind, new: &NewTranscript, outcome: &str) {
    tracing::warn!(
        source.kind = source_kind.as_str(),
        transcript.segments = new.segment_count,
        transcript.unreadable_bodies = new.unreadable_bodies,
        pipeline.outcome = outcome,
        "transcript stored with unreadable bodies; a deploy of a newer pipeline version runs it again"
    );
}

/// A transcript the transcribe step stored, with its hash.
pub(crate) struct KeptTranscript {
    pub transcript: Transcript,
    pub sha256: TranscriptSha256,
}

/// The kept transcript of `revision`. The steps after transcribe run only on a kept one.
pub(crate) async fn kept(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
) -> Result<KeptTranscript, StepFault> {
    let Some(stored) = store
        .transcript(meeting, revision)
        .await
        .map_err(|error| StepFault::store(&error))?
    else {
        // A chain queues later steps only after transcribe stored one. An mc-imported job, such
        // as a failed extraction, can still run on a meeting whose note gave no transcript.
        let what = format!(
            "no transcript is stored for input revision {}",
            revision.as_i64()
        );
        return Err(imported::missing_input(store, meeting, what).await);
    };
    match stored.verdict {
        TranscriptVerdict::Kept => {}
        TranscriptVerdict::TooShort => {
            return Err(StepFault::needs_code_fix(
                "the step ran on a call too short for a note".to_owned(),
            ));
        }
    }
    let transcript = serde_json::from_value(stored.transcript)
        .map_err(|error| StepFault::needs_code_fix(format!("stored transcript: {error}")))?;
    Ok(KeptTranscript {
        transcript,
        sha256: stored.transcript_sha256,
    })
}
