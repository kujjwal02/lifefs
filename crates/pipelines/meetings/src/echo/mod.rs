//! Echo reconciliation (mrec 4.7): after the window merge, a mic line that only repeats remote
//! speech heard through the user's speakers is muted. The model proposes whole mic lines through
//! `AgentRunner`; a pure validator checks every proposal. Text only: no audio leaves the desktop
//! for this.
//!
//! The model call is its own job (decision 90, [`pass`]), so a transcript never waits for the
//! runner. The transcribe step only applies a stored judgement of its merge ([`applied`]); the
//! note first renders with every mic line, and a judgement that mutes lines queues a new input
//! revision, whose transcribe step applies it.
//!
//! The 0.4 s word drop in the window merge runs before this and is a separate pre-filter, never
//! a fallback for a failed model call.

mod pass;
mod propose;
mod record;
mod validate;

pub(crate) use pass::judged;

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_agents::Failure;
use lifefs_core::{MeetingId, Transcript};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::fault::StepFault;
use crate::windows::{LineOrigin, Merged};
use record::JudgementKey;

/// The whole pass over every chunk. Inside the 15 min lease cap (`MAX_RUN_TIME`), so the step
/// never outlives its lease; chunks run side by side, so a one-hour call ends well inside it.
const ECHO_DEADLINE: Duration = Duration::from_mins(12);

/// Which stem a judged line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Track {
    /// The user's microphone.
    Mic,
    /// The call app's audio: everyone else.
    System,
}

/// One speech-to-text line as the model and the validator see it. The wire names match the
/// prompt's examples.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct EchoLine {
    /// The line's position in the merged transcript.
    pub seq: u32,
    pub track: Track,
    #[serde(rename = "start")]
    pub start_ms: u64,
    #[serde(rename = "end")]
    pub end_ms: u64,
    pub speaker: String,
    pub text: String,
}

/// One proposed mute: a whole mic line and the remote lines it repeats. The stored judgement
/// keeps the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DuplicateMicSpan {
    pub mic_seq: u32,
    pub system_seqs: Vec<u32>,
    #[serde(rename = "start")]
    pub start_ms: u64,
    #[serde(rename = "end")]
    pub end_ms: u64,
}

/// Why a reconciliation muted nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EchoFailure {
    #[error("the model call failed: {0}")]
    Agent(Failure),
    #[error("the proposal failed the validator, even after a repair turn")]
    InvalidProposal,
    #[error("the transcript is too large to judge")]
    TooLarge,
    #[error("the merge gave a different number of line origins than lines")]
    OriginMismatch,
}

impl EchoFailure {
    /// The `error.kind` log value.
    const fn code(self) -> &'static str {
        match self {
            Self::Agent(failure) => failure.code(),
            Self::InvalidProposal => "echo_invalid_proposal",
            Self::TooLarge => "echo_too_large",
            Self::OriginMismatch => "echo_origin_mismatch",
        }
    }
}

/// What the transcribe step did with the echo judgement of its merge.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EchoOutcome {
    /// Settings name no runner lifefs has, so no judgement applies.
    Off,
    /// The merge made no mic speech line or no remote speech line.
    NothingToJudge,
    /// No valid stored judgement of this merge yet; the echo pass job judges it.
    NotJudged,
    /// A stored judgement of the same merge by the same judge was applied.
    Reused {
        muted_seqs: BTreeSet<u32>,
    },
    Failed(EchoFailure),
}

impl EchoOutcome {
    /// The `pipeline.outcome` log value.
    const fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "echo_off",
            Self::NothingToJudge => "echo_nothing_to_judge",
            Self::NotJudged => "echo_not_judged",
            Self::Reused { .. } => "echo_reused",
            Self::Failed(_) => "echo_failed",
        }
    }
}

/// The lines the judge reads, with the key of their judgement. `Err` when the merge's origins
/// do not line up with its lines.
struct Judgeable {
    lines: Vec<EchoLine>,
    key: JudgementKey,
}

/// Whether the settings turn the echo pass on: only a runner lifefs has can judge.
const fn is_on(settings: &Settings) -> bool {
    match settings.llm.provider {
        // The extract step reports a provider with no runner to the user; here it only means
        // no judge.
        None | Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => false,
        Some(LlmProvider::ClaudeCode) => true,
    }
}

/// The echo lines of `merged` and their key. `NothingToJudge` when either track is missing.
fn judgeable(meeting: MeetingId, merged: &Merged) -> Result<Judgeable, StepFault> {
    // `zip` stops at the shorter side, so a mismatch would judge lines under the wrong origin.
    if merged.origins.len() != merged.transcript.segments.len() {
        return Err(StepFault::needs_code_fix(
            EchoFailure::OriginMismatch.to_string(),
        ));
    }
    let lines = echo_lines(&merged.transcript, &merged.origins);
    let key = JudgementKey::of(meeting, &lines)?;
    Ok(Judgeable { lines, key })
}

fn has_both_tracks(lines: &[EchoLine]) -> bool {
    let has_track = |track: Track| lines.iter().any(|line| line.track == track);
    has_track(Track::Mic) && has_track(Track::System)
}

/// The merge without the mic lines a stored judgement of the same merge muted, each kept line
/// with its origin. The transcribe step calls this and never the model: with no valid stored
/// judgement, or with the echo pass off, the merge stays as it is.
///
/// # Errors
/// A store fault.
pub(crate) async fn applied(
    store: &Store,
    meeting: MeetingId,
    merged: Merged,
    settings: &Settings,
) -> Result<Merged, StepFault> {
    let outcome = if is_on(settings) {
        match judgeable(meeting, &merged) {
            Err(_fault) => EchoOutcome::Failed(EchoFailure::OriginMismatch),
            Ok(judgeable) if !has_both_tracks(&judgeable.lines) => EchoOutcome::NothingToJudge,
            Ok(judgeable) => match record::stored(store, &judgeable.key, &judgeable.lines).await? {
                Some(decisions) => EchoOutcome::Reused {
                    muted_seqs: muted_seqs(&decisions),
                },
                None => EchoOutcome::NotJudged,
            },
        }
    } else {
        EchoOutcome::Off
    };
    log_outcome(&outcome);
    let EchoOutcome::Reused { muted_seqs } = &outcome else {
        return Ok(merged);
    };
    let Merged {
        mut transcript,
        counts,
        origins,
    } = merged;
    let (segments, origins) = transcript
        .segments
        .into_iter()
        .zip(origins)
        .enumerate()
        .filter(|(index, _)| u32::try_from(*index).is_ok_and(|seq| !muted_seqs.contains(&seq)))
        .map(|(_, line)| line)
        .unzip();
    transcript.segments = segments;
    Ok(Merged {
        transcript,
        counts,
        origins,
    })
}

fn muted_seqs(decisions: &[DuplicateMicSpan]) -> BTreeSet<u32> {
    decisions.iter().map(|decision| decision.mic_seq).collect()
}

/// The speech-to-text lines of the merged transcript, each with its segment index as seq.
/// Caption lines are left out: the call app already names their speaker, so none is an echo
/// target, and the windows that take speech hold no caption line to cite.
fn echo_lines(transcript: &Transcript, origins: &[LineOrigin]) -> Vec<EchoLine> {
    transcript
        .segments
        .iter()
        .zip(origins)
        .enumerate()
        .filter_map(|(index, (segment, origin))| {
            let track = match origin {
                LineOrigin::Caption => return None,
                LineOrigin::MicSpeech => Track::Mic,
                LineOrigin::RemoteSpeech(_) => Track::System,
            };
            let start_ms = whole_ms(segment.start_s);
            Some(EchoLine {
                seq: u32::try_from(index).ok()?,
                track,
                start_ms,
                // A one-word line can round to an empty span, which the validator refuses.
                end_ms: whole_ms(segment.end_s).max(start_ms.saturating_add(1)),
                speaker: segment.speaker.clone(),
                text: segment.text.clone(),
            })
        })
        .collect()
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a call offset is clamped to zero or more and is far below 2^64 ms"
)]
fn whole_ms(call_s: f64) -> u64 {
    (call_s.max(0.0) * 1000.0).round() as u64
}

// One tracing call per function: each macro expansion counts toward the cognitive complexity
// lint.
fn log_outcome(outcome: &EchoOutcome) {
    match outcome {
        EchoOutcome::Off | EchoOutcome::NothingToJudge | EchoOutcome::NotJudged => {
            log_skipped(outcome);
        }
        EchoOutcome::Reused { muted_seqs } => log_reused(outcome, muted_seqs.len()),
        EchoOutcome::Failed(failure) => log_failed(outcome, *failure),
    }
}

fn log_skipped(outcome: &EchoOutcome) {
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        "echo judgement not applied"
    );
}

fn log_reused(outcome: &EchoOutcome, muted_lines: usize) {
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        transcript.muted_echo_lines = muted_lines,
        "stored echo judgement applied"
    );
}

fn log_failed(outcome: &EchoOutcome, failure: EchoFailure) {
    tracing::warn!(
        pipeline.outcome = outcome.as_str(),
        error.kind = failure.code(),
        "echo judgement not applied; the transcript keeps every mic line"
    );
}
