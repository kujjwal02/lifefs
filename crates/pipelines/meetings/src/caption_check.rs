//! The caption check job (decision 122): asks the model whether one revision's captions make
//! sense, stores the verdict, and opens a new revision when the verdict changes the merge. The
//! transcript of that revision is already stored, so the note never waits for the model; the
//! new revision's transcribe step reads the verdict through [`stored_reading`]. From mc
//! `transcribe/coherence.rs` at 9ea7e3a, where the check ran inline before the merge.
//!
//! The check is on only when the settings name Claude Code, as the echo pass is. It is due only
//! when the free checks pass and a `garbled` verdict would send a window to speech, so most
//! calls cost no model turn.

use lifefs_agents::AgentRunner as _;
use lifefs_core::{
    CaptionVerdict, ClosedSet as _, InputRevision, MeetingId, PipelineVersion, Transcript,
};
use lifefs_settings::{LlmProvider, Settings};
use lifefs_store::call_audio::TranscriptRerun;
use lifefs_store::{CaptionVerdictKey, CaptionVerdictWrite, NewCaptionVerdict, Store};

use crate::coherence::{self, CaptionReading, CaptionSample, CoherenceFailure};
use crate::extract;
use crate::fault::StepFault;
use crate::transcribe;
use crate::windows;

/// What one caption check job did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    /// Settings name no Claude Code runner; no model call was made.
    Off,
    /// The owner forced speech, a free check already flags the captions, or no verdict could
    /// change a window.
    NotDue,
    /// A verdict for the same sample and prompt is stored already. The transaction that stored
    /// it queued the merge it needs.
    Stored,
    /// The model judged the sample and the verdict is stored.
    Judged(CaptionVerdict),
}

impl CheckOutcome {
    /// The `pipeline.outcome` log value.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "caption_check_off",
            Self::NotDue => "caption_check_not_due",
            Self::Stored => "caption_check_stored",
            Self::Judged(_) => "caption_check_judged",
        }
    }

    /// Whether the transcript must be merged again to apply the verdict.
    pub(crate) const fn changes_merge(self) -> bool {
        match self {
            Self::Judged(verdict) => verdict.changes_merge(),
            Self::Off | Self::NotDue | Self::Stored => false,
        }
    }
}

/// The caption check job's body. A verdict that changes the merge queues the transcribe step
/// on a new revision, in the transaction that stores the verdict.
///
/// # Errors
/// A store or parse fault, or the failed model call as its job failure kind.
pub(crate) async fn run(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
    pipeline_version: &PipelineVersion,
) -> Result<CheckOutcome, StepFault> {
    let outcome = checked(store, meeting, revision, settings, pipeline_version).await?;
    log_checked(outcome);
    Ok(outcome)
}

async fn checked(
    store: &Store,
    meeting: MeetingId,
    revision: InputRevision,
    settings: &Settings,
    pipeline_version: &PipelineVersion,
) -> Result<CheckOutcome, StepFault> {
    if !is_on(settings) {
        return Ok(CheckOutcome::Off);
    }
    let input = transcribe::revision_input(store, meeting, revision).await?;
    let sample = CaptionSample::of(&input.captions);
    if sample.line_count() == 0
        || !windows::is_caption_check_due(&input.captions, &input.audio_lines, input.mode)
    {
        return Ok(CheckOutcome::NotDue);
    }
    let question_sha256 = sample.question_sha256();
    let key = CaptionVerdictKey {
        meeting,
        question_sha256: &question_sha256,
    };
    if store
        .caption_verdict(&key)
        .await
        .map_err(|error| StepFault::store(&error))?
        .is_some()
    {
        return Ok(CheckOutcome::Stored);
    }
    let runner = extract::claude_code(settings)?;
    let verdict = coherence::judged(&runner, &sample)
        .await
        .map_err(|failure| {
            log_failed(failure);
            StepFault::of_kind(failure.failure_kind(), failure.to_string())
        })?;
    log_sampled(sample.line_count());
    let write = store
        .put_caption_verdict(&NewCaptionVerdict {
            key,
            runner: runner.kind().as_str(),
            model: runner.model(),
            verdict,
            revision,
            pipeline_version,
        })
        .await
        .map_err(|error| StepFault::store(&error))?;
    match write {
        CaptionVerdictWrite::Stored { rerun, .. } => log_rerun(rerun),
        // A run that lost a race takes the first verdict, so both merges agree. The first run
        // queued the rerun.
        CaptionVerdictWrite::Raced(_) => {}
    }
    Ok(CheckOutcome::Judged(write.verdict()))
}

/// The stored verdict on the sample of `captions`, for the merge. `NotJudged` when the check
/// never judged this sample.
///
/// # Errors
/// A store fault, also for a stored name this build does not know.
pub(crate) async fn stored_reading(
    store: &Store,
    meeting: MeetingId,
    captions: &Transcript,
) -> Result<CaptionReading, StepFault> {
    let sample = CaptionSample::of(captions);
    if sample.line_count() == 0 {
        return Ok(CaptionReading::NotJudged);
    }
    let question_sha256 = sample.question_sha256();
    let key = CaptionVerdictKey {
        meeting,
        question_sha256: &question_sha256,
    };
    let stored = store
        .caption_verdict(&key)
        .await
        .map_err(|error| StepFault::store(&error))?;
    Ok(stored.map_or(CaptionReading::NotJudged, CaptionReading::Judged))
}

const fn is_on(settings: &Settings) -> bool {
    match settings.llm.provider {
        // The extract step reports a provider with no runner to the user; here it only means
        // no check.
        None | Some(LlmProvider::Anthropic | LlmProvider::OpenaiCompatible) => false,
        Some(LlmProvider::ClaudeCode) => true,
    }
}

// One tracing macro per function: each adds enough branches to push a caller over the cognitive
// complexity limit.
fn log_checked(outcome: CheckOutcome) {
    let verdict = match outcome {
        CheckOutcome::Judged(verdict) => Some(verdict.as_str()),
        CheckOutcome::Off | CheckOutcome::NotDue | CheckOutcome::Stored => None,
    };
    tracing::info!(
        pipeline.outcome = outcome.as_str(),
        transcript.caption_verdict = verdict,
        "caption check finished"
    );
}

/// A meeting with input, as every checked one has, gets `Queued` or `Held` for a verdict that
/// changes the merge, and `NotDue` for one that does not. `CallOpen` and `NoCall` do not occur.
fn log_rerun(rerun: TranscriptRerun) {
    let outcome = match rerun {
        TranscriptRerun::Queued => "transcribe_queued",
        TranscriptRerun::Held => "transcribe_held",
        TranscriptRerun::CallOpen => "call_open",
        TranscriptRerun::NoCall => "no_call",
        TranscriptRerun::NotDue => "transcribe_not_due",
    };
    tracing::info!(
        pipeline.outcome = outcome,
        "the caption verdict asked for a new transcript merge"
    );
}

fn log_sampled(sample_lines: usize) {
    tracing::debug!(
        transcript.sample_lines = sample_lines,
        "the model judged the caption sample"
    );
}

fn log_failed(failure: CoherenceFailure) {
    tracing::warn!(
        pipeline.outcome = "caption_check_failed",
        error.kind = failure.code(),
        "caption check failed; the transcript keeps its captions until a retry judges them"
    );
}
