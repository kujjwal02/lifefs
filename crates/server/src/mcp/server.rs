//! `POST /mcp`: the MCP streamable HTTP endpoint, with plain JSON responses and no session.
//!
//! Hand-written JSON-RPC 2.0 instead of the `rmcp` crate, as tech debt: the scope check for
//! each tool needs the token's scopes inside the dispatcher, and the phase 4 run allowed one
//! compile, too few to fit `rmcp`'s handler types around that check.
//!
//! The route guard only opens the route. This handler reads the token's scopes again and
//! checks [`MeetingTool::permits`] for every tool it lists or runs, so a token never reaches
//! a tool its scopes do not open, whatever the route table accepts.

use std::collections::BTreeSet;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use lifefs_core::TokenScope;
use serde::Deserialize;
use serde_json::{Value, json};

use super::calls::{ToolFailure, call_tool};
use super::tool::{MeetingTool, ToolAccess};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::bearer::presented_hash;
use crate::guard::store_failure;

/// Sent when the client names no protocol version.
const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

const PARSE_ERROR: i32 = -32700;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// In JSON-RPC's range for server-defined errors: the token lacks the tool's scope.
const SCOPE_REFUSED: i32 = -32001;

/// One JSON-RPC message. A message without `id` is a notification and gets no response.
#[derive(Deserialize)]
struct RpcMessage {
    id: Option<Value>,
    method: String,
    params: Option<Value>,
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
/// `tools/list` shows only the tools the token's scopes open, and `tools/call` refuses the
/// others with error -32001.
#[utoipa::path(
    post,
    path = "/mcp",
    tag = "mcp",
    security(("bearer" = [])),
    request_body(content = serde_json::Value, description = "One JSON-RPC 2.0 message"),
    responses(
        (status = 200, description = "The JSON-RPC response", body = serde_json::Value),
        (status = 202, description = "A notification was accepted"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn mcp(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let scopes = match token_scopes(&app, &headers).await {
        Ok(scopes) => scopes,
        Err(error) => return error.into_response(),
    };
    let Ok(message) = serde_json::from_slice::<RpcMessage>(&body) else {
        // Batches left the protocol in 2025-06-18, so an array fails here too.
        let error = RpcError::new(PARSE_ERROR, "The body is not one JSON-RPC message.");
        return rpc_response(&Value::Null, Err(error));
    };
    // A notification never runs a tool: without an id the caller could not see a refusal.
    let Some(id) = message.id else {
        return StatusCode::ACCEPTED.into_response();
    };
    let outcome = match RpcMethod::from_name(&message.method) {
        Some(method) => dispatch(&app, &scopes, method, message.params).await,
        None => Err(RpcError::new(METHOD_NOT_FOUND, "Unknown method.")),
    };
    rpc_response(&id, outcome)
}

/// The scopes of the token on this request. The guard authorized the same token for the
/// route but leaves no scopes in `Caller`, so they are read again here. A token revoked
/// between the two reads is refused.
async fn token_scopes(
    app: &AppState,
    headers: &HeaderMap,
) -> Result<BTreeSet<TokenScope>, ApiError> {
    let presented = presented_hash(headers.get(AUTHORIZATION))?;
    let token = app
        .store
        .active_token(&presented)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Unauthenticated,
                "This token is unknown or revoked.",
            )
        })?;
    Ok(token.scopes)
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

fn initialize(params: Option<&Value>) -> Value {
    let protocol_version = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);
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
    if !tool.permits(scopes) {
        return Err(scope_refused(tool));
    }
    let arguments = params.arguments.unwrap_or_else(|| json!({}));
    Ok(tool_reply(tool, call_tool(app, tool, &arguments).await))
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
            needed_scope(tool)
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

/// The weakest scope that opens the tool, as the token commands spell it.
const fn needed_scope(tool: MeetingTool) -> &'static str {
    match tool.access() {
        ToolAccess::Read => "agent_read",
        ToolAccess::Control => "agent_control",
        // No agent scope stops a call: the tool follows `POST /calls/{call_id}/stop`.
        ToolAccess::CallStop => "admin",
    }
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
