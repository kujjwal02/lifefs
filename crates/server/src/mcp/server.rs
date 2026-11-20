//! `POST /mcp`: the MCP streamable HTTP endpoint, with plain JSON responses and no session.
//!
//! Hand-written JSON-RPC 2.0 instead of the `rmcp` crate, as tech debt: moving to `rmcp`'s
//! `StreamableHttpService` changes the wire rules the `lifefs mcp` relay depends on (accept
//! headers, SSE replies, per-request protocol headers), so the relay must move with it.
//!
//! The route guard opens the route and leaves the token's scopes in [`Caller`]. This handler
//! makes a [`PermittedTool`](super::tool::PermittedTool) from those scopes for every tool it
//! runs, so a token never reaches a tool its scopes do not open.

use std::collections::BTreeSet;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use lifefs_core::TokenScope;
use serde::Deserialize;
use serde_json::{Value, json};

use super::calls::{ToolFailure, call_tool};
use super::tool::MeetingTool;
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::guard::Caller;

/// The protocol versions this endpoint speaks, newest first. Both answer with plain JSON and
/// need no session or batch. A client that asks for another version gets the first.
const PROTOCOL_VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];
const PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// In JSON-RPC's range for server-defined errors: the token lacks the tool's scope.
const SCOPE_REFUSED: i32 = -32001;

/// One JSON-RPC request or notification. A message without `id` is a notification and gets no
/// response.
#[derive(Deserialize)]
struct RpcMessage {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    params: Option<Value>,
}

/// What the body holds, once it is JSON.
enum Inbound {
    Request {
        id: Value,
        method: String,
        params: Option<Value>,
    },
    Notification,
    /// A response to a server request. This server sends none, so it is accepted and dropped.
    Response,
    /// The body does not parse as JSON: error -32700.
    NotJson,
    /// JSON that is not one valid request: error -32600.
    Invalid {
        id: Value,
        reason: &'static str,
    },
}

/// The methods that get a response.
#[derive(Debug, Clone, Copy)]
enum RpcMethod {
    Initialize,
    Ping,
    ToolsList,
    ToolsCall,
}

impl RpcMethod {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "initialize" => Some(Self::Initialize),
            "ping" => Some(Self::Ping),
            "tools/list" => Some(Self::ToolsList),
            "tools/call" => Some(Self::ToolsCall),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct ToolCallParams {
    name: String,
    arguments: Option<Value>,
}

/// A JSON-RPC error object.
struct RpcError {
    code: i32,
    message: String,
}

impl RpcError {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// The MCP endpoint for agents. One JSON-RPC message per request; a notification gets 202.
/// Any agent token opens the route: `agent_read` opens the read tools, `agent_control` adds
/// `edit_note`, and `stop_recording` needs `admin` (decision 56). `tools/list` shows only the tools
/// the token's scopes open, and `tools/call` refuses the others with error -32001. A body that is
/// not JSON gets -32700; JSON that is not one request, such as a batch, gets -32600.
#[utoipa::path(
    post,
    path = "/mcp",
    tag = "mcp",
    security(("bearer" = [])),
    request_body(content = serde_json::Value, description = "One JSON-RPC 2.0 message"),
    responses(
        (status = 200, description = "The JSON-RPC response", body = serde_json::Value),
        (status = 202, description = "A notification or a response was accepted"),
        (status = 400, description = "The MCP-Protocol-Version header names a version this server does not speak"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no agent scope", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn mcp(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(version) = headers.get(PROTOCOL_VERSION_HEADER)
        && !version
            .to_str()
            .is_ok_and(|version| PROTOCOL_VERSIONS.contains(&version))
    {
        return (
            StatusCode::BAD_REQUEST,
            "MCP-Protocol-Version names a version this server does not speak.",
        )
            .into_response();
    }
    match inbound(&body) {
        Inbound::Request { id, method, params } => {
            let outcome = match RpcMethod::from_name(&method) {
                Some(method) => dispatch(&app, &caller.scopes, method, params).await,
                None => Err(RpcError::new(METHOD_NOT_FOUND, "Unknown method.")),
            };
            rpc_response(&id, outcome)
        }
        // A notification never runs a tool: without an id the caller could not see a refusal.
        Inbound::Notification | Inbound::Response => StatusCode::ACCEPTED.into_response(),
        Inbound::NotJson => rpc_response(
            &Value::Null,
            Err(RpcError::new(PARSE_ERROR, "The body is not JSON.")),
        ),
        Inbound::Invalid { id, reason } => {
            rpc_response(&id, Err(RpcError::new(INVALID_REQUEST, reason)))
        }
    }
}

/// Sorts the body into a request, a notification, a response or an invalid message.
fn inbound(body: &[u8]) -> Inbound {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return Inbound::NotJson;
    };
    let Value::Object(fields) = &message else {
        // Batches left the protocol in 2025-06-18.
        return Inbound::Invalid {
            id: Value::Null,
            reason: "The body is not one JSON-RPC message; batches are not supported.",
        };
    };
    // An error answer carries the request's id only when the id itself is valid.
    let id = match fields.get("id") {
        Some(id @ (Value::String(_) | Value::Number(_))) => id.clone(),
        Some(_) | None => Value::Null,
    };
    if !fields.contains_key("method")
        && (fields.contains_key("result") || fields.contains_key("error"))
    {
        return Inbound::Response;
    }
    let Ok(parsed) = serde_json::from_value::<RpcMessage>(message) else {
        return Inbound::Invalid {
            id,
            reason: "A request needs jsonrpc, method and an optional id and params.",
        };
    };
    if parsed.jsonrpc != "2.0" {
        return Inbound::Invalid {
            id,
            reason: "jsonrpc must be \"2.0\".",
        };
    }
    match parsed.id {
        None => Inbound::Notification,
        Some(id @ (Value::String(_) | Value::Number(_))) => Inbound::Request {
            id,
            method: parsed.method,
            params: parsed.params,
        },
        Some(_) => Inbound::Invalid {
            id: Value::Null,
            reason: "id must be a string or a number.",
        },
    }
}

async fn dispatch(
    app: &AppState,
    scopes: &BTreeSet<TokenScope>,
    method: RpcMethod,
    params: Option<Value>,
) -> Result<Value, RpcError> {
    match method {
        RpcMethod::Initialize => Ok(initialize(params.as_ref())),
        RpcMethod::Ping => Ok(json!({})),
        RpcMethod::ToolsList => Ok(tools_list(scopes)),
        RpcMethod::ToolsCall => tools_call(app, scopes, params).await,
    }
}

/// Answers with the client's version when this server speaks it, else with the newest one, as
/// the MCP lifecycle rules ask. The client then decides whether to go on.
fn initialize(params: Option<&Value>) -> Value {
    let protocol_version = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str)
        .and_then(|asked| PROTOCOL_VERSIONS.into_iter().find(|known| *known == asked))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": protocol_version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "lifefs", "version": env!("CARGO_PKG_VERSION") },
    })
}

/// Only the tools this token may call, so an agent is not offered a tool it will be refused.
fn tools_list(scopes: &BTreeSet<TokenScope>) -> Value {
    let tools: Vec<Value> = MeetingTool::ALL
        .into_iter()
        .filter(|tool| tool.permits(scopes))
        .map(|tool| {
            json!({
                "name": tool.name(),
                "description": tool.description(),
                "inputSchema": tool.input_schema(),
            })
        })
        .collect();
    json!({ "tools": tools })
}

async fn tools_call(
    app: &AppState,
    scopes: &BTreeSet<TokenScope>,
    params: Option<Value>,
) -> Result<Value, RpcError> {
    let params: ToolCallParams = serde_json::from_value(params.unwrap_or(Value::Null))
        .map_err(|_unparsed| RpcError::new(INVALID_PARAMS, "params needs a tool name."))?;
    let tool = MeetingTool::from_name(&params.name)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "Unknown tool."))?;
    // The scope check comes before any argument parsing or store call.
    let Some(permitted) = tool.permit(scopes) else {
        return Err(scope_refused(tool));
    };
    let arguments = params.arguments.unwrap_or_else(|| json!({}));
    Ok(tool_reply(
        tool,
        call_tool(app, permitted, &arguments).await,
    ))
}

fn scope_refused(tool: MeetingTool) -> RpcError {
    tracing::warn!(
        tool.name = tool.name(),
        error.kind = "tool_scope_refused",
        "tool call refused"
    );
    RpcError::new(
        SCOPE_REFUSED,
        format!(
            "The tool {} needs a token with the {} scope.",
            tool.name(),
            tool.needed_scope()
        ),
    )
}

/// A tool's failure is a tool result with `isError`, not a JSON-RPC error, so the agent sees it.
fn tool_reply(tool: MeetingTool, outcome: Result<Value, ToolFailure>) -> Value {
    match outcome {
        Ok(view) => {
            tracing::info!(tool.name = tool.name(), "tool call done");
            json!({
                "content": [{ "type": "text", "text": view.to_string() }],
                "structuredContent": view,
                "isError": false,
            })
        }
        Err(failure) => {
            log_tool_failed(tool, &failure);
            json!({
                "content": [{ "type": "text", "text": failure.message() }],
                "isError": true,
            })
        }
    }
}

// Apart from `tool_reply`: each tracing macro expansion counts toward the cognitive complexity
// lint.
fn log_tool_failed(tool: MeetingTool, failure: &ToolFailure) {
    tracing::warn!(
        tool.name = tool.name(),
        error.kind = failure.kind(),
        "tool call failed"
    );
}

fn rpc_response(id: &Value, outcome: Result<Value, RpcError>) -> Response {
    let body = match outcome {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": error.code, "message": error.message },
        }),
    };
    Json(body).into_response()
}
