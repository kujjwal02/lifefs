//! One `claude -p` process in stream-json mode. Repair turns reuse the open conversation, and no
//! session file with the prompt is written.

use std::process::Stdio;
use std::time::Duration;

use futures::StreamExt as _;
use serde::Deserialize;
use tokio::io::AsyncWriteExt as _;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{Instant, timeout_at};
use tokio_util::codec::{FramedRead, LinesCodec, LinesCodecError};

use crate::failure::Failure;
use crate::reply::TurnReply;

// A turn on a 60-minute call took under a minute in meeting-capture's testing; Opus on a busy
// plan can take several. A hung `claude` is caught here, long before the caller's deadline.
const TURN_TIMEOUT: Duration = Duration::from_mins(5);

// A notes reply is tens of KiB; a longer line is a broken stream.
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// An open `claude` process. Dropping it kills the process.
pub(super) struct Session {
    // Held for `kill_on_drop`.
    _child: Child,
    stdin: ChildStdin,
    lines: FramedRead<ChildStdout, LinesCodec>,
    /// The caller's deadline for the whole call. Each turn also ends after `TURN_TIMEOUT`.
    deadline: Instant,
}

/// The parts of a stream-json event this runner reads.
#[derive(Deserialize)]
struct StreamEvent {
    #[serde(rename = "type")]
    kind: String,
    /// On `assistant` events: why the call failed, such as `authentication_failed`.
    error: Option<String>,
    message: Option<AssistantMessage>,
    // On the `result` event.
    is_error: Option<bool>,
    result: Option<String>,
    structured_output: Option<serde_json::Value>,
    stop_reason: Option<String>,
    api_error_status: Option<u16>,
    usage: Option<TurnUsage>,
}

/// The token counts on a `result` event. A two-turn run on Claude Code 2.1.327 showed they
/// count that turn only; `modelUsage` and `total_cost_usd` count the whole session.
#[derive(Deserialize)]
struct TurnUsage {
    #[serde(default, rename = "input_tokens")]
    uncached_input: u64,
    #[serde(default, rename = "cache_read_input_tokens")]
    cache_read_input: u64,
    #[serde(default, rename = "cache_creation_input_tokens")]
    cache_creation_input: u64,
    #[serde(default, rename = "output_tokens")]
    output: u64,
}

/// Tokens a call used across its turns. Input counts cached tokens too, as the OpenTelemetry
/// semantic convention for `gen_ai.usage.input_tokens` asks.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct TokenUsage {
    pub(super) input_tokens: u64,
    pub(super) output_tokens: u64,
}

impl TokenUsage {
    fn add_turn(&mut self, turn: &TurnUsage) {
        self.input_tokens = self
            .input_tokens
            .saturating_add(turn.uncached_input)
            .saturating_add(turn.cache_read_input)
            .saturating_add(turn.cache_creation_input);
        self.output_tokens = self.output_tokens.saturating_add(turn.output);
    }
}

#[derive(Deserialize)]
struct AssistantMessage {
    stop_reason: Option<String>,
}

/// What the `assistant` events of one turn said before its `result` event.
#[derive(Default)]
struct TurnSignals {
    error_kind: Option<String>,
    stopped_at_limit: bool,
}

impl Session {
    /// Starts the process. Every flag keeps it a plain function call: no tools, no settings, no
    /// plugins, no session file.
    pub(super) fn open(mut command: Command, deadline: Instant) -> Result<Self, Failure> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| Failure::Exited)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Failure::Exited);
        };
        Ok(Self {
            _child: child,
            stdin,
            lines: FramedRead::new(stdout, LinesCodec::new_with_max_length(MAX_LINE_BYTES)),
            deadline,
        })
    }

    /// Sends one user message and waits for the turn's `result` event, until `TURN_TIMEOUT` or
    /// the call's deadline, whichever comes first. Adds the turn's tokens to `usage`, also when
    /// the turn failed.
    pub(super) async fn exchange(
        &mut self,
        message: &str,
        usage: &mut TokenUsage,
    ) -> Result<TurnReply, Failure> {
        let mut line = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": message},
        })
        .to_string();
        line.push('\n');
        let turn_limit = Instant::now() + TURN_TIMEOUT;
        // Which limit ends a reply that does not come, so the error names it.
        let (turn_deadline, timed_out) = if self.deadline <= turn_limit {
            (self.deadline, Failure::Timeout)
        } else {
            (turn_limit, Failure::TurnTimeout)
        };
        // A prompt is larger than the pipe buffer, so a stalled claude would block the write.
        timeout_at(turn_deadline, async {
            self.stdin.write_all(line.as_bytes()).await?;
            self.stdin.flush().await
        })
        .await
        .map_err(|_| timed_out)?
        .map_err(|_| Failure::Exited)?;

        let mut signals = TurnSignals::default();
        loop {
            let line = match timeout_at(turn_deadline, self.lines.next()).await {
                Err(_) => return Err(timed_out),
                Ok(None | Some(Err(LinesCodecError::Io(_)))) => return Err(Failure::Exited),
                Ok(Some(Err(LinesCodecError::MaxLineLengthExceeded))) => {
                    return Err(Failure::InvalidReply);
                }
                Ok(Some(Ok(line))) => line,
            };
            // Claude Code adds event types over time; unknown or malformed lines are skipped.
            let Ok(event) = serde_json::from_str::<StreamEvent>(&line) else {
                continue;
            };
            match event.kind.as_str() {
                "assistant" => signals.read(event),
                "result" => {
                    if let Some(turn) = &event.usage {
                        usage.add_turn(turn);
                    }
                    return finish_turn(event, &signals);
                }
                _ => {}
            }
        }
    }
}

impl TurnSignals {
    fn read(&mut self, event: StreamEvent) {
        if event.error.is_some() {
            self.error_kind = event.error;
        }
        if event
            .message
            .and_then(|message| message.stop_reason)
            .is_some_and(|reason| reason == "max_tokens")
        {
            self.stopped_at_limit = true;
        }
    }
}

fn finish_turn(event: StreamEvent, signals: &TurnSignals) -> Result<TurnReply, Failure> {
    if signals.stopped_at_limit || event.stop_reason.as_deref() == Some("max_tokens") {
        return Err(Failure::Truncated);
    }
    if event.is_error == Some(true) {
        return Err(classify(
            signals.error_kind.as_deref(),
            event.api_error_status,
        ));
    }
    Ok(match event.structured_output {
        Some(object) => TurnReply::Structured(object),
        None => TurnReply::Text(event.result.unwrap_or_default()),
    })
}

/// Maps Claude Code's error kind and the API status to a `Failure`.
fn classify(error_kind: Option<&str>, api_status: Option<u16>) -> Failure {
    match (error_kind, api_status) {
        (Some("authentication_failed" | "oauth_org_not_allowed"), _) | (_, Some(401 | 403)) => {
            Failure::SignIn
        }
        (Some("rate_limit"), _) | (_, Some(429)) => Failure::RateLimit,
        (_, Some(408 | 500..=599)) => Failure::Unavailable,
        _ => Failure::Rejected,
    }
}
