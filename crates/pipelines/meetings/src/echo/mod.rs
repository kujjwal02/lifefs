//! Echo reconciliation (mrec 4.7): after the window merge, a mic line that only repeats remote
//! speech heard through the user's speakers is muted. The model proposes whole mic lines through
//! `AgentRunner`; a pure validator checks every proposal; any failure leaves the transcript as
//! the merge made it. Text only: no audio leaves the desktop for this.
//!
//! The 0.4 s word drop in the window merge runs before this and is a separate pre-filter, never
//! a fallback for a failed model call.

mod propose;
mod record;
mod validate;

use std::collections::BTreeSet;
use std::time::Duration;

use lifefs_agents::{AgentRunner, Failure};
use lifefs_core::{MeetingId, Transcript};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::extract;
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
    #[error("the settings name a model the runner does not have")]
    RunnerSettings,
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
            Self::RunnerSettings => "echo_runner_settings",
            Self::OriginMismatch => "echo_origin_mismatch",
        }
    }
}

/// What a reconciliation did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EchoOutcome {
    /// Settings name no runner lifefs has; no model call was made.
    Off,
    /// The merge made no mic speech line or no remote speech line.
    NothingToJudge,
    /// Every proposal passed the validator. The set can be empty.
    Judged {
        muted_seqs: BTreeSet<u32>,
    },
    /// A stored judgement of the same merge with the same prompt; no model call was made.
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
            Self::Judged { .. } => "echo_judged",
            Self::Reused { .. } => "echo_reused",
            Self::Failed(_) => "echo_failed",
        }
    }
}

/// The merged transcript without the mic lines that repeat remote speech. A failure of any kind
/// returns the transcript unchanged. A merge judged before by the same judge takes the stored
/// judgement once the validator passes it, and a new judgement is stored.
///
/// # Errors
/// A store fault, or `NeedsCodeFix` when a judgement does not serialize.
pub(crate) async fn reconciled(
    store: &Store,
    meeting: MeetingId,
    merged: Merged,
    settings: &Settings,
) -> Result<Transcript, StepFault> {
    let Merged {
        mut transcript,
        origins,
        ..
    } = merged;
    // `zip` stops at the shorter side, so a mismatch would judge lines under the wrong origin.
    let outcome = if origins.len() == transcript.segments.len() {
        let key = JudgementKey::of(meeting, &transcript)?;
        outcome(store, &key, &echo_lines(&transcript, &origins), settings).await?
    } else {
        EchoOutcome::Failed(EchoFailure::OriginMismatch)
    };
    log_outcome(&outcome);
    match outcome {
        EchoOutcome::Judged { muted_seqs } | EchoOutcome::Reused { muted_seqs } => {
            let mut seq = 0_u32;
            transcript.segments.retain(|_| {
                let is_kept = !muted_seqs.contains(&seq);
                seq = seq.saturating_add(1);
                is_kept
            });
            Ok(transcript)
        }
        EchoOutcome::Off | EchoOutcome::NothingToJudge | EchoOutcome::Failed(_) => Ok(transcript),
    }
}

async fn outcome(
    store: &Store,
    key: &JudgementKey,
    lines: &[EchoLine],
    settings: &Settings,
) -> Result<EchoOutcome, StepFault> {
    let has_track = |track: Track| lines.iter().any(|line| line.track == track);
    if !has_track(Track::Mic) || !has_track(Track::System) {
        return Ok(EchoOutcome::NothingToJudge);
    }
    // The settings come first: an echo pass turned off mutes nothing, stored or not.
    let runner = match settings.llm.provider {
        // The extract step reports a provider with no runner to the user; here it only means
        // no judge.
        None | Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => {
            return Ok(EchoOutcome::Off);
        }
        Some(LlmProvider::ClaudeCode) => match extract::claude_code(settings) {
            Ok(runner) => runner,
            Err(_fault) => return Ok(EchoOutcome::Failed(EchoFailure::RunnerSettings)),
        },
    };
    if let Some(decisions) = record::stored(store, key, lines).await? {
        return Ok(EchoOutcome::Reused {
            muted_seqs: muted_seqs(&decisions),
        });
    }
    match propose::proposed(&runner, lines, Instant::now() + ECHO_DEADLINE).await {
        Ok(decisions) => {
            let judged_by = record::JudgedBy {
                runner: runner.kind().as_str(),
                model: runner.model(),
            };
            let decisions = record::put(store, key, judged_by, decisions, lines).await?;
            Ok(EchoOutcome::Judged {
                muted_seqs: muted_seqs(&decisions),
            })
        }
        Err(failure) => Ok(EchoOutcome::Failed(failure)),
    }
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
                LineOrigin::RemoteSpeech => Track::System,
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
        EchoOutcome::Off | EchoOutcome::NothingToJudge => log_skipped(outcome),
        EchoOutcome::Judged { muted_seqs } | EchoOutcome::Reused { muted_seqs } => {
            log_judged(outcome, muted_seqs.len());
        }
        EchoOutcome::Failed(failure) => log_failed(outcome, *failure),
    }
}

fn log_skipped(outcome: &EchoOutcome) {
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        "echo reconciliation skipped"
    );
}

fn log_judged(outcome: &EchoOutcome, muted_lines: usize) {
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        transcript.muted_echo_lines = muted_lines,
        "echo reconciliation finished"
    );
}

fn log_failed(outcome: &EchoOutcome, failure: EchoFailure) {
    tracing::warn!(
        pipeline.outcome = outcome.as_str(),
        error.kind = failure.code(),
        "echo reconciliation failed; the transcript keeps every mic line"
    );
}
