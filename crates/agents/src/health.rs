//! `lifefs agents check`: one tiny typed call that proves a runner works from this process.

use std::time::{Duration, Instant as StdInstant};

use lifefs_settings::ServerZone;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::time::{Instant, timeout};

use crate::failure::Failure;
use crate::{AgentRunner, RunnerKind};

// Covers a cold `claude` start, the environment capture and one short model turn.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

// `claude auth status` reads local files and makes no model call.
const AUTH_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_AUTH_STATUS_BYTES: u64 = 16 * 1024;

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

/// Who pays for a Claude Code run, as `claude auth status` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeBilling {
    /// Signed in with a Claude plan (`claude.ai` or `oauth_token`).
    Plan,
    /// Signed in, but runs bill an API account.
    ApiAccount,
    SignedOut,
}

/// The part of `claude auth status` the check reads. The email is left out so it cannot reach a log.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    auth_method: String,
}

impl AuthStatus {
    fn billing(&self) -> ClaudeBilling {
        match (self.logged_in, self.auth_method.as_str()) {
            (false, _) => ClaudeBilling::SignedOut,
            (true, "claude.ai" | "oauth_token") => ClaudeBilling::Plan,
            (true, _) => ClaudeBilling::ApiAccount,
        }
    }
}

/// Runs `command`, which the Claude Code runner builds as `claude auth status` with the login
/// environment and profile, and reports who is billed. It makes no model call, so it also tells a
/// signed-out CLI from a plan limit.
///
/// # Errors
///
/// Returns `Failure::Exited` when the command does not start or print the status, and
/// `Failure::Timeout` when it prints nothing in time.
pub(crate) async fn claude_billing(mut command: Command) -> Result<ClaudeBilling, Failure> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Failure::Exited)?;
    let Some(stdout) = child.stdout.take() else {
        return Err(Failure::Exited);
    };
    let mut text = String::new();
    timeout(
        AUTH_STATUS_TIMEOUT,
        stdout.take(MAX_AUTH_STATUS_BYTES).read_to_string(&mut text),
    )
    .await
    .map_err(|_| Failure::Timeout)?
    .map_err(|_| Failure::Exited)?;
    let status: AuthStatus = serde_json::from_str(&text).map_err(|_| Failure::Exited)?;
    Ok(status.billing())
}
