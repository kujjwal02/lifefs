//! The echo pass job (decision 90): judges the merge of one input revision through the model
//! and stores the judgement. The transcript of that revision is already stored with every mic
//! line, so a judgement that mutes lines opens a new revision, whose transcribe step applies it
//! and renders the note again. A failure is a job failure with its own retries; the note keeps
//! every mic line meanwhile.

use std::collections::BTreeSet;

use lifefs_agents::{AgentRunner as _, Failure};
use lifefs_core::{FailureKind, MeetingId};
use lifefs_settings::Settings;
use lifefs_store::Store;
use tokio::time::Instant;

use super::record::{self, JudgedBy};
use super::{ECHO_DEADLINE, EchoFailure, has_both_tracks, is_on, judgeable, muted_seqs, propose};
use crate::extract;
use crate::fault::StepFault;
use crate::windows::Merged;

/// What one echo pass job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PassOutcome {
    /// Settings name no runner lifefs has; no model call was made.
    Off,
    /// The merge made no mic speech line or no remote speech line.
    NothingToJudge,
    /// A stored judgement of the same merge by the same judge exists; the transcribe step has
    /// applied it.
    Stored,
    /// Every proposal passed the validator and the judgement is stored. The set can be empty.
    Judged { muted_seqs: BTreeSet<u32> },
}

impl PassOutcome {
    /// The `pipeline.outcome` log value.
    const fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "echo_off",
            Self::NothingToJudge => "echo_nothing_to_judge",
            Self::Stored => "echo_stored",
            Self::Judged { .. } => "echo_judged",
        }
    }

    /// Whether the transcript must be made again to drop muted lines.
    pub(crate) fn mutes_lines(&self) -> bool {
        match self {
            Self::Judged { muted_seqs } => !muted_seqs.is_empty(),
            Self::Off | Self::NothingToJudge | Self::Stored => false,
        }
    }
}

/// Judges `merged`, the merge of the revision the job runs on, and stores the judgement.
///
/// # Errors
/// A store fault, or the failure of the model call as its job failure kind.
pub(crate) async fn judged(
    store: &Store,
    meeting: MeetingId,
    merged: &Merged,
    settings: &Settings,
) -> Result<PassOutcome, StepFault> {
    let outcome = judgement(store, meeting, merged, settings).await;
    if let Ok(outcome) = &outcome {
        log_judged(outcome);
    }
    outcome
}

async fn judgement(
    store: &Store,
    meeting: MeetingId,
    merged: &Merged,
    settings: &Settings,
) -> Result<PassOutcome, StepFault> {
    if !is_on(settings) {
        return Ok(PassOutcome::Off);
    }
    let judgeable = judgeable(meeting, merged)?;
    if !has_both_tracks(&judgeable.lines) {
        return Ok(PassOutcome::NothingToJudge);
    }
    if record::stored(store, &judgeable.key, &judgeable.lines)
        .await?
        .is_some()
    {
        return Ok(PassOutcome::Stored);
    }
    let runner = extract::claude_code(settings)?;
    let decisions = propose::proposed(&runner, &judgeable.lines, Instant::now() + ECHO_DEADLINE)
        .await
        .map_err(|failure| {
            log_failed(failure);
            StepFault::of_kind(failure_kind(failure), failure.to_string())
        })?;
    let judged_by = JudgedBy {
        runner: runner.kind().as_str(),
        model: runner.model(),
    };
    let decisions = record::put(
        store,
        &judgeable.key,
        judged_by,
        decisions,
        &judgeable.lines,
    )
    .await?;
    Ok(PassOutcome::Judged {
        muted_seqs: muted_seqs(&decisions),
    })
}

/// The job failure kind of a failed judgement. A runner the user must fix waits for them; a
/// transcript the judge cannot fit, or a merge that breaks its own shape, waits for a code fix;
/// everything else retries.
const fn failure_kind(failure: EchoFailure) -> FailureKind {
    match failure {
        EchoFailure::Agent(Failure::NotInstalled | Failure::Environment(_) | Failure::SignIn) => {
            FailureKind::NeedsUser
        }
        EchoFailure::TooLarge | EchoFailure::OriginMismatch => FailureKind::NeedsCodeFix,
        EchoFailure::Agent(
            Failure::RateLimit
            | Failure::Unavailable
            | Failure::Exited
            | Failure::Timeout
            | Failure::TurnTimeout
            | Failure::Truncated
            | Failure::InvalidReply
            | Failure::Rejected,
        )
        | EchoFailure::InvalidProposal => FailureKind::Transient,
    }
}

// One tracing call per function: each macro expansion counts toward the cognitive complexity
// lint.
fn log_judged(outcome: &PassOutcome) {
    let muted_lines = match outcome {
        PassOutcome::Judged { muted_seqs } => muted_seqs.len(),
        PassOutcome::Off | PassOutcome::NothingToJudge | PassOutcome::Stored => 0,
    };
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        transcript.muted_echo_lines = muted_lines,
        "echo pass finished"
    );
}

fn log_failed(failure: EchoFailure) {
    tracing::warn!(
        pipeline.outcome = "echo_failed",
        error.kind = failure.code(),
        "echo pass failed; the transcript keeps every mic line until a retry judges it"
    );
}
