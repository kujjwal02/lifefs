//! The model's proposals, chunk by chunk. Each chunk holds at most 32 mic lines to judge and
//! the lines within 5 s of them as context. A chunk whose reply fails the validator gets one
//! repair call; a second failure fails the whole pass. From mrec `pi/src/duplicates.rs`
//! (`reconcile_duplicates`).

use std::time::Duration;

use lifefs_agents::AgentRunner;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;

use super::validate::{self, NEARBY_MS};
use super::{DuplicateMicSpan, EchoFailure, EchoLine, Track};

const SYSTEM: &str = concat!(include_str!("system.txt"), include_str!("examples.json"));

/// The SHA-256 of what judges a merge: the system prompt with its examples, and the source of
/// the code that picks the lines, builds the request and validates the reply. A stored
/// judgement counts only for the judge that made it. Hashing the source means no version number
/// can be left behind when a rule changes; an edit that changes no rule costs one model call
/// per merge.
pub(super) fn judge_sha256() -> [u8; 32] {
    let mut judge = Sha256::new();
    for part in [
        SYSTEM,
        include_str!("mod.rs"),
        include_str!("propose.rs"),
        include_str!("validate.rs"),
    ] {
        judge.update(part.as_bytes());
    }
    judge.finalize().into()
}

/// Mic lines judged in one call. The prompt states the same number.
const MAX_TARGETS: usize = 32;
const MAX_CONTEXT_LINES: usize = 1_024;
/// mrec's cap on one prompt, whatever the window.
const MAX_PROMPT_BYTES: usize = 256 * 1024;
/// Room kept for the reply and the runner's schema text.
const REPLY_ROOM_BYTES: usize = 2_048;
const CHUNK_DEADLINE: Duration = Duration::from_mins(2);
/// Model calls in flight at once. Small, so one meeting does not take every runner slot.
const CHUNK_LANES: usize = 3;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reply {
    duplicates: Vec<DuplicateMicSpan>,
}

struct Chunk {
    target_seqs: Vec<u32>,
    context: Vec<EchoLine>,
}

#[derive(Clone, Copy)]
enum Attempt {
    First,
    Repair,
}

/// Every mute the model proposes for `lines`, validated per chunk and again as one set.
///
/// # Errors
/// [`EchoFailure`] when a call fails, a chunk does not fit the prompt budget, or a proposal
/// fails the validator after its repair call. No partial set is returned.
pub(super) async fn proposed<R: AgentRunner>(
    runner: &R,
    lines: &[EchoLine],
    deadline: Instant,
) -> Result<Vec<DuplicateMicSpan>, EchoFailure> {
    validate::index(lines)?;
    let budget_bytes = prompt_budget_bytes(runner.context_window_tokens());
    let mut ordered: Vec<&EchoLine> = lines.iter().collect();
    ordered.sort_by_key(|line| (line.start_ms, line.seq));
    let microphones: Vec<&EchoLine> = ordered
        .iter()
        .copied()
        .filter(|line| line.track == Track::Mic)
        .collect();
    let mut chunks = Vec::new();
    let mut judged_count = 0;
    while let Some(remaining) = microphones.get(judged_count..)
        && !remaining.is_empty()
    {
        let chunk = fitting_chunk(&ordered, remaining, budget_bytes)?;
        judged_count += chunk.target_seqs.len();
        chunks.push(chunk);
    }
    // The first failure in any lane drops the other lanes: no partial set is kept.
    let (first, second, third) = tokio::try_join!(
        judged_lane(runner, &chunks, 0, deadline),
        judged_lane(runner, &chunks, 1, deadline),
        judged_lane(runner, &chunks, 2, deadline),
    )?;
    let mut decisions = [first, second, third].concat();
    decisions.sort_by_key(|decision| (decision.start_ms, decision.mic_seq));
    validate::validate(&decisions, lines)?;
    Ok(decisions)
}

/// The prompt budget for a window of `context_window_tokens`: 0.6 of it at one byte per token,
/// as mrec sizes it, under [`MAX_PROMPT_BYTES`]. The rest of the window holds the reply.
fn prompt_budget_bytes(context_window_tokens: u32) -> usize {
    let budget = u64::from(context_window_tokens) * 3 / 5;
    usize::try_from(budget).map_or(MAX_PROMPT_BYTES, |budget| budget.min(MAX_PROMPT_BYTES))
}

/// The largest chunk from the front of `remaining` that fits `budget_bytes`: 32 targets,
/// halved until the context fits.
fn fitting_chunk(
    ordered: &[&EchoLine],
    remaining: &[&EchoLine],
    budget_bytes: usize,
) -> Result<Chunk, EchoFailure> {
    let mut target_count = remaining.len().min(MAX_TARGETS);
    loop {
        let targets = remaining.get(..target_count).unwrap_or_default();
        // `remaining` is in start order, so the first target starts first.
        let Some(first) = targets.first() else {
            return Err(EchoFailure::TooLarge);
        };
        let from_ms = first.start_ms.saturating_sub(NEARBY_MS);
        let to_ms = targets
            .iter()
            .map(|line| line.end_ms)
            .fold(first.end_ms, u64::max)
            .saturating_add(NEARBY_MS);
        let chunk = Chunk {
            target_seqs: targets.iter().map(|line| line.seq).collect(),
            context: ordered
                .iter()
                .filter(|line| line.start_ms < to_ms && line.end_ms > from_ms)
                .map(|line| (*line).clone())
                .collect(),
        };
        let prompt_bytes = SYSTEM.len() + envelope(&chunk, Attempt::First).to_string().len();
        if chunk.context.len() <= MAX_CONTEXT_LINES
            && prompt_bytes + REPLY_ROOM_BYTES <= budget_bytes
        {
            return Ok(chunk);
        }
        if target_count == 1 {
            return Err(EchoFailure::TooLarge);
        }
        target_count = target_count.div_ceil(2);
    }
}

/// Every `CHUNK_LANES`-th chunk from `lane`, one model call at a time.
async fn judged_lane<R: AgentRunner>(
    runner: &R,
    chunks: &[Chunk],
    lane: usize,
    deadline: Instant,
) -> Result<Vec<DuplicateMicSpan>, EchoFailure> {
    let mut decisions = Vec::new();
    for chunk in chunks.iter().skip(lane).step_by(CHUNK_LANES) {
        decisions.extend(judged_chunk(runner, chunk, deadline).await?);
    }
    Ok(decisions)
}

async fn judged_chunk<R: AgentRunner>(
    runner: &R,
    chunk: &Chunk,
    deadline: Instant,
) -> Result<Vec<DuplicateMicSpan>, EchoFailure> {
    for attempt in [Attempt::First, Attempt::Repair] {
        let chunk_deadline = (Instant::now() + CHUNK_DEADLINE).min(deadline);
        let reply: Reply = match runner
            .run_typed(SYSTEM, &envelope(chunk, attempt), chunk_deadline)
            .await
        {
            Ok(reply) => reply,
            Err(failure) => match (attempt, failure.failure) {
                (Attempt::First, lifefs_agents::Failure::InvalidReply) => continue,
                (
                    Attempt::First | Attempt::Repair,
                    lifefs_agents::Failure::NotInstalled
                    | lifefs_agents::Failure::Environment(_)
                    | lifefs_agents::Failure::SignIn
                    | lifefs_agents::Failure::RateLimit
                    | lifefs_agents::Failure::Unavailable
                    | lifefs_agents::Failure::Exited
                    | lifefs_agents::Failure::Timeout
                    | lifefs_agents::Failure::TurnTimeout
                    | lifefs_agents::Failure::Truncated
                    | lifefs_agents::Failure::InvalidReply
                    | lifefs_agents::Failure::Rejected,
                ) => return Err(EchoFailure::Agent(failure.failure)),
            },
        };
        let is_within_targets = reply.duplicates.len() <= MAX_TARGETS
            && reply
                .duplicates
                .iter()
                .all(|decision| chunk.target_seqs.contains(&decision.mic_seq));
        if is_within_targets
            && validate::validate_chunk(&reply.duplicates, &chunk.context, &chunk.target_seqs)
                .is_ok()
        {
            return Ok(reply.duplicates);
        }
    }
    Err(EchoFailure::InvalidProposal)
}

fn envelope(chunk: &Chunk, attempt: Attempt) -> serde_json::Value {
    let is_repair = match attempt {
        Attempt::First => false,
        Attempt::Repair => true,
    };
    json!({
        "operation": "duplicate_microphone_speech",
        "source_data": {
            "target_mic_seqs": chunk.target_seqs,
            "transcript": chunk.context,
        },
        "repair": is_repair,
    })
}
