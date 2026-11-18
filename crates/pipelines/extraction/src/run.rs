//! The repair loop: ask, judge the reply, and send its errors back until it fits or the repair
//! turns run out. Ported from meeting-capture `crates/pipeline/src/llm/mod.rs` `converse`. mc
//! kept one conversation open; `AgentRunner` makes one call per turn, so each repair turn sends
//! the transcript again with the failed reply and its errors.

use lifefs_agents::AgentRunner;
use lifefs_core::Transcript;
use tokio::time::Instant;

use crate::notes::MeetingNotes;
use crate::prompt::{CallContext, Prompt};
use crate::reply::{self, ReplyVerdict, Turn};
use crate::{
    Extraction, ExtractionFailure, ExtractionOutcome, ExtractionRun, MAX_REPAIR_TURNS,
    PROMPT_VERSION,
};

/// Extracts checked notes from `transcript` through `runner`, with at most
/// [`MAX_REPAIR_TURNS`] repair turns, all before `deadline`. Never fails: see
/// [`ExtractionOutcome`].
pub async fn extract<R: AgentRunner>(
    runner: &R,
    transcript: &Transcript,
    context: CallContext<'_>,
    deadline: Instant,
) -> ExtractionRun {
    let prompt = Prompt::new(transcript, context);
    let mut run = ExtractionRun {
        prompt_version: PROMPT_VERSION,
        runner: runner.kind(),
        model: runner.model().to_owned(),
        repair_turns: 0,
        outcome: ExtractionOutcome::Empty,
    };
    if prompt.is_empty() {
        return run;
    }
    let system = prompt.system();
    let mut envelope = prompt.envelope();
    run.outcome = loop {
        let turn = if run.repair_turns >= MAX_REPAIR_TURNS {
            Turn::Last
        } else {
            Turn::CanRepair
        };
        let notes = match runner
            .run_typed::<MeetingNotes>(&system, &envelope, deadline)
            .await
        {
            Ok(notes) => notes,
            Err(failure) => {
                break ExtractionOutcome::Partial(ExtractionFailure::from_runner(failure.failure));
            }
        };
        // Kept for the repair envelope, since the judge consumes the notes.
        let reply_json = serde_json::to_value(&notes).unwrap_or_default();
        match reply::judge(notes, &prompt, turn) {
            ReplyVerdict::Accepted(accepted) => {
                break ExtractionOutcome::Complete(Extraction {
                    notes: accepted.notes,
                    quote_checks: accepted.quote_checks,
                    dropped_item_count: accepted.dropped_item_count,
                    dropped_caption_fix_count: accepted.dropped_caption_fix_count,
                });
            }
            ReplyVerdict::Rejected { errors } => {
                break ExtractionOutcome::Partial(ExtractionFailure::ReplyRejected {
                    error_count: errors.len(),
                });
            }
            ReplyVerdict::Repair { errors } => {
                run.repair_turns += 1;
                log_repair(run.repair_turns, errors.len());
                envelope = prompt.repair_envelope(&reply_json, &errors);
            }
        }
    };
    log_outcome(&run);
    run
}

// Errors quote the reply, so only their count is logged.
fn log_repair(repair_turn: u8, error_count: usize) {
    tracing::info!(
        extraction.repair_turns = repair_turn,
        extraction.repair.error_count = error_count,
        "reply does not fit; sending a repair turn"
    );
}

fn log_outcome(run: &ExtractionRun) {
    match &run.outcome {
        ExtractionOutcome::Complete(extraction) => log_complete(run, extraction),
        ExtractionOutcome::Partial(failure) => log_partial(run, *failure),
        ExtractionOutcome::Empty => tracing::info!(
            extraction.prompt_version = run.prompt_version,
            "transcript has no spoken line; no extraction"
        ),
    }
}

fn log_complete(run: &ExtractionRun, extraction: &Extraction) {
    let counts = extraction.verdict_counts();
    tracing::info!(
        extraction.prompt_version = run.prompt_version,
        extraction.repair_turns = run.repair_turns,
        extraction.quotes.exact = counts.exact,
        extraction.quotes.neighbour = counts.neighbour,
        extraction.quotes.fuzzy = counts.fuzzy,
        extraction.quotes.moved = counts.moved,
        extraction.quotes.failed = counts.failed,
        extraction.items.dropped = extraction.dropped_item_count,
        "extraction complete"
    );
}

fn log_partial(run: &ExtractionRun, failure: ExtractionFailure) {
    tracing::warn!(
        extraction.prompt_version = run.prompt_version,
        extraction.repair_turns = run.repair_turns,
        error.kind = failure.code(),
        "extraction gave no notes; the note will be partial"
    );
}
