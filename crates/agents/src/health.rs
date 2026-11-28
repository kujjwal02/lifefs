//! `lifefs agents check`: one tiny typed call that proves a runner works from this process.

use std::time::{Duration, Instant as StdInstant};

use lifefs_settings::ServerZone;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::time::Instant;

use crate::failure::Failure;
use crate::{AgentRunner, RunnerKind};

// Covers a cold `claude` start, the environment capture and one short model turn.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

const CHECK_SYSTEM: &str = "You are a health check, not a chat assistant. Reply with exactly one \
    JSON object that matches the given JSON schema. No prose, no Markdown, no code fence.";

/// The reply the check asks for. Its content is not judged: a parsed reply is a working runner.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CheckReply {
    #[expect(
        dead_code,
        reason = "parsed to prove the reply fits the schema, never read"
    )]
    word: String,
}

/// Whether a runner answered a typed call, and when it was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerHealth {
    pub runner: RunnerKind,
    pub model: String,
    pub checked_at: jiff::Timestamp,
    pub duration_ms: u64,
    pub outcome: HealthOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthOutcome {
    Ready,
    Failing(Failure),
}

impl RunnerHealth {
    /// `claude-code (sonnet) at 2026-11-18 21:26:17 UTC+05:30: ok in 2601 ms`, the check time in
    /// `zone`: the server's zone (decision 127), never the machine's, which is UTC on a server.
    #[must_use]
    pub fn line(&self, zone: &ServerZone) -> String {
        let head = format!(
            "{} ({}) at {}",
            self.runner.as_str(),
            self.model,
            zone.stamp(self.checked_at)
        );
        match self.outcome {
            HealthOutcome::Ready => format!("{head}: ok in {} ms", self.duration_ms),
            HealthOutcome::Failing(failure) => format!(
                "{head}: failed after {} ms: {failure} [{}]",
                self.duration_ms,
                failure.code()
            ),
        }
    }
}

/// Runs one tiny typed call through `runner` and reports ok or the failure.
pub async fn check(runner: &impl AgentRunner) -> RunnerHealth {
    let checked_at = jiff::Timestamp::now();
    let started = StdInstant::now();
    let envelope = serde_json::json!({ "operation": "health_check", "word": "ready" });
    let outcome = runner
        .run_typed::<CheckReply>(CHECK_SYSTEM, &envelope, Instant::now() + CHECK_TIMEOUT)
        .await;
    RunnerHealth {
        runner: runner.kind(),
        model: runner.model().to_owned(),
        checked_at,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        outcome: match outcome {
            Ok(_) => HealthOutcome::Ready,
            Err(error) => HealthOutcome::Failing(error.failure),
        },
    }
}
