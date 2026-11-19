//! `lifefs mcp`: a stdio MCP server that relays each JSON-RPC line to `POST /mcp` on
//! lifefs-server (decision 17), for agents that start MCP servers as child processes.
//!
//! The server checks the token's scopes for every tool; this relay checks nothing. The token
//! is read from the file `LIFEFS_TOKEN_FILE` names and goes only into the `Authorization` header.
//! Token bytes in the environment or on argv are refused: an MCP client config would store them
//! as plain text and every child process would inherit them.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};
use url::Url;

use crate::registry::{Context, RunCommand};

/// The server's default `listen_addr`.
const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:7420";
const SERVER_URL_VARIABLE: &str = "LIFEFS_SERVER_URL";
const TOKEN_FILE_VARIABLE: &str = "LIFEFS_TOKEN_FILE";
/// Refused when set: it would hold token bytes.
const TOKEN_BYTES_VARIABLE: &str = "LIFEFS_TOKEN";
/// JSON-RPC's server-defined range: the relay could not get an answer from lifefs-server.
const RELAY_FAILED: i32 = -32000;

#[derive(clap::Args)]
pub(crate) struct Mcp {}

/// Why one line got no JSON-RPC answer from the server. No variant holds header text.
enum RelayFailure {
    Unreachable,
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
    async fn run(self, _context: &Context) -> anyhow::Result<ExitCode> {
        let endpoint = endpoint()?;
        let authorization = authorization()?;
        let client = reqwest::Client::new();
        let mut line = String::new();
        loop {
            line.clear();
            // A blocking read: the CLI runtime has one thread and this command does one thing.
            let bytes_read = std::io::stdin()
                .read_line(&mut line)
                .context("could not read stdin")?;
            if bytes_read == 0 {
                return Ok(ExitCode::SUCCESS);
            }
            let request = line.trim();
            if request.is_empty() {
                continue;
            }
            let answer = match relay(&client, &endpoint, &authorization, request).await {
                Ok(answer) => answer,
                Err(failure) => failure_line(request, &failure),
            };
            if let Some(answer) = answer {
                write_line(&answer)?;
            }
        }
    }
}

fn endpoint() -> anyhow::Result<Url> {
    let base =
        std::env::var(SERVER_URL_VARIABLE).unwrap_or_else(|_unset| DEFAULT_SERVER_URL.to_owned());
    let base = Url::parse(&base).with_context(|| format!("{SERVER_URL_VARIABLE} is not a URL"))?;
    base.join("/mcp")
        .with_context(|| format!("{SERVER_URL_VARIABLE} cannot hold the /mcp path"))
}

/// The `Authorization` header value, marked sensitive so no debug output prints it. The
/// errors name the variable and never the token.
fn authorization() -> anyhow::Result<HeaderValue> {
    if std::env::var_os(TOKEN_BYTES_VARIABLE).is_some() {
        anyhow::bail!(
            "{TOKEN_BYTES_VARIABLE} is set; unset it and set {TOKEN_FILE_VARIABLE} to the path of a token file"
        );
    }
    let token_path = std::env::var_os(TOKEN_FILE_VARIABLE).map(PathBuf::from).ok_or_else(|| {
        anyhow::anyhow!(
            "{TOKEN_FILE_VARIABLE} is not set; set it to the path of a file that holds a token from `lifefs tokens issue`"
        )
    })?;
    let metadata = std::fs::metadata(&token_path).map_err(|_unreadable| {
        anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} cannot be read")
    })?;
    if is_exposed(&metadata) {
        anyhow::bail!(
            "the file in {TOKEN_FILE_VARIABLE} is open to group or others; run `chmod 600` on it"
        );
    }
    let token = std::fs::read_to_string(&token_path).map_err(|_unreadable| {
        anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} cannot be read")
    })?;
    let mut value =
        HeaderValue::from_str(&format!("Bearer {}", token.trim())).map_err(|_invalid| {
            anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} holds a character a header cannot")
        })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Whether another local user can read the token file.
#[cfg(unix)]
fn is_exposed(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    const GROUP_OR_OTHERS: u32 = 0o077;
    metadata.mode() & GROUP_OR_OTHERS != 0
}

#[cfg(not(unix))]
fn is_exposed(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Sends one JSON-RPC line. `None` is a notification the server accepted with an empty body.
async fn relay(
    client: &reqwest::Client,
    endpoint: &Url,
    authorization: &HeaderValue,
    request: &str,
) -> Result<Option<Value>, RelayFailure> {
    let response = client
        .post(endpoint.clone())
        .header(AUTHORIZATION, authorization.clone())
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .body(request.to_owned())
        .send()
        .await
        .map_err(|_transport| RelayFailure::Unreachable)?;
    let status = response.status();
    let body = response
        .bytes()
        .await
        .map_err(|_transport| RelayFailure::Unreachable)?;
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
        return Ok(None);
    }
    serde_json::from_slice::<Value>(&body)
        .map(Some)
        .map_err(|_not_json| RelayFailure::NotJson)
}

/// The JSON-RPC error for a request that has an `id`. A notification gets no line, since the
/// client waits for none; its failure goes to stderr.
fn failure_line(request: &str, failure: &RelayFailure) -> Option<Value> {
    let id = serde_json::from_str::<Value>(request)
        .ok()
        .and_then(|message| message.get("id").cloned());
    match id {
        Some(id) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": RELAY_FAILED, "message": failure.message() },
        })),
        None => {
            // A full stderr must not stop the relay.
            let _ignored = writeln!(std::io::stderr(), "lifefs mcp: {}", failure.message());
            None
        }
    }
}

/// One answer per line, flushed, because the client reads stdout as a stream.
fn write_line(answer: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{answer}")?;
    out.flush()
}
