//! `lifefs agents check`: one tiny typed call that proves a runner works from this process.

use std::time::{Duration, Instant as StdInstant};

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

impl std::fmt::Display for RunnerHealth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let local = self.checked_at.to_zoned(jiff::tz::TimeZone::system());
        write!(
            formatter,
            "{} ({}) at {}: ",
            self.runner.as_str(),
            self.model,
            local.strftime("%Y-%m-%d %H:%M:%S %Z"),
        )?;
        match self.outcome {
            HealthOutcome::Ready => write!(formatter, "ok in {} ms", self.duration_ms),
            HealthOutcome::Failing(failure) => write!(
                formatter,
                "failed after {} ms: {failure} [{}]",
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
