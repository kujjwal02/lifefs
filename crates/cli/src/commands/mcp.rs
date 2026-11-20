//! `lifefs mcp`: a stdio MCP server that relays each JSON-RPC line to `POST /mcp` on
//! lifefs-server (decision 17), for agents that start MCP servers as child processes.
//!
//! The server checks the token's scopes for every tool; this relay checks nothing. The token
//! is read from the file `LIFEFS_TOKEN_FILE` names and goes only into the `Authorization` header.
//! Token bytes in the environment or on argv are refused: an MCP client config would store them
//! as plain text and every child process would inherit them.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use url::Url;

use crate::config::{SERVER_URL_VARIABLE, TOKEN_FILE_VARIABLE};
use crate::registry::{Context, RunCommand};

/// JSON-RPC's server-defined range: the relay could not get an answer from lifefs-server.
const RELAY_FAILED: i32 = -32000;
/// A tool call reads one page or changes one note; a stalled server must not hold the agent.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(clap::Args)]
pub(crate) struct Mcp {}

/// Why one line got no JSON-RPC answer from the server. No variant holds header text.
enum RelayFailure {
    Unreachable,
    TimedOut,
    Http {
        status: u16,
        message: Option<String>,
    },
    NotJson,
}

impl RelayFailure {
    fn message(&self) -> String {
        match self {
            Self::Unreachable => {
                format!("lifefs-server cannot be reached. Check {SERVER_URL_VARIABLE}.")
            }
            Self::TimedOut => format!(
                "lifefs-server did not answer within {} s.",
                REQUEST_TIMEOUT.as_secs()
            ),
            Self::Http {
                status,
                message: Some(message),
            } => format!("lifefs-server answered HTTP {status}: {message}"),
            Self::Http {
                status,
                message: None,
            } => format!("lifefs-server answered HTTP {status}."),
            Self::NotJson => "lifefs-server sent a body that is not JSON.".to_owned(),
        }
    }
}

impl RunCommand for Mcp {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let target = context.config.require_server()?;
        let authorization = authorization(&target.token_file)?;
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("could not build the HTTP client")?;
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Some(line) = lines.next_line().await.context("could not read stdin")? {
            let request = line.trim();
            if request.is_empty() {
                continue;
            }
            let messages = match relay(&client, &target.endpoint, &authorization, request).await {
                Ok(messages) => messages,
                Err(failure) => failure_line(request, &failure).into_iter().collect(),
            };
            for message in &messages {
                write_line(message)?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// The `Authorization` header value, marked sensitive so no debug output prints it. The file
/// is opened once and checked on the open handle, so a file swapped in after the check is never
/// read. The errors name the variable and never the token.
fn authorization(token_path: &std::path::Path) -> anyhow::Result<HeaderValue> {
    let unreadable = || anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} cannot be read");
    let mut file = File::open(token_path).map_err(|_unreadable| unreadable())?;
    let metadata = file.metadata().map_err(|_unreadable| unreadable())?;
    if is_exposed(&metadata) {
        anyhow::bail!(
            "the file in {TOKEN_FILE_VARIABLE} is open to group or others, or another user owns it; \
             run `chmod 600` on it as its owner"
        );
    }
    let mut token = String::new();
    file.read_to_string(&mut token)
        .map_err(|_unreadable| unreadable())?;
    let mut value =
        HeaderValue::from_str(&format!("Bearer {}", token.trim())).map_err(|_invalid| {
            anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} holds a character a header cannot")
        })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Whether another local user can read or replace the token file, as ssh checks a private key.
#[cfg(unix)]
fn is_exposed(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    const GROUP_OR_OTHERS: u32 = 0o077;
    metadata.mode() & GROUP_OR_OTHERS != 0 || metadata.uid() != rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn is_exposed(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Sends one JSON-RPC line and returns the messages the server sent back, in order. None is a
/// notification the server accepted with an empty body.
async fn relay(
    client: &reqwest::Client,
    endpoint: &Url,
    authorization: &HeaderValue,
    request: &str,
) -> Result<Vec<Value>, RelayFailure> {
    let response = client
        .post(endpoint.clone())
        .header(AUTHORIZATION, authorization.clone())
        .header(CONTENT_TYPE, "application/json")
        // The streamable HTTP transport refuses a client that cannot take both with 406.
        .header(ACCEPT, "application/json, text/event-stream")
        .body(request.to_owned())
        .send()
        .await
        .map_err(|error| transport_failure(&error))?;
    let status = response.status();
    let is_event_stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let body = response
        .bytes()
        .await
        .map_err(|error| transport_failure(&error))?;
    if !status.is_success() {
        // The server's `ApiError` body: its message holds no secret.
        let message = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|error| {
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        return Err(RelayFailure::Http {
            status: status.as_u16(),
            message,
        });
    }
    if body.is_empty() {
        return Ok(Vec::new());
    }
    if is_event_stream {
        return event_stream_messages(&body);
    }
    serde_json::from_slice::<Value>(&body)
        .map(|message| vec![message])
        .map_err(|_not_json| RelayFailure::NotJson)
}

/// The JSON-RPC messages in a `text/event-stream` body, one per event, in order. The server can
/// send requests and notifications before the reply, and the stdio client takes each of them,
/// so the relay passes them all on. An event with no data, such as the priming event that only
/// sets an event id, holds no message. The relay sends one request and reads the whole body, so
/// it needs only the `data:` field of the SSE format. The workspace has no SSE crate, and this
/// batch adds no dependency.
fn event_stream_messages(body: &[u8]) -> Result<Vec<Value>, RelayFailure> {
    let text = std::str::from_utf8(body).map_err(|_not_utf8| RelayFailure::NotJson)?;
    let normalized = text.replace("\r\n", "\n");
    let mut messages = Vec::new();
    for event in normalized.split("\n\n") {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|data| data.strip_prefix(' ').unwrap_or(data))
            .collect();
        let joined = data.join("\n");
        if joined.trim().is_empty() {
            continue;
        }
        let message =
            serde_json::from_str::<Value>(&joined).map_err(|_not_json| RelayFailure::NotJson)?;
        messages.push(message);
    }
    Ok(messages)
}

fn transport_failure(error: &reqwest::Error) -> RelayFailure {
    if error.is_timeout() {
        RelayFailure::TimedOut
    } else {
        RelayFailure::Unreachable
    }
}

/// The JSON-RPC error for a request that has an `id`. A notification gets no line, since the
/// client waits for none; its failure goes to stderr.
fn failure_line(request: &str, failure: &RelayFailure) -> Option<Value> {
    let id = serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|message| message.get("id").cloned());
    let Some(id) = id else {
        // A full stderr must not stop the relay.
        let _ignored = writeln!(std::io::stderr(), "lifefs mcp: {}", failure.message());
        return None;
    };
    Some(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": RELAY_FAILED, "message": failure.message() },
    }))
}

/// One answer per line, flushed, because the client reads stdout as a stream.
fn write_line(answer: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{answer}")?;
    out.flush()
}
