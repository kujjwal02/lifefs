//! `POST /mcp`: the MCP streamable HTTP endpoint, served by `rmcp`'s `StreamableHttpService`.
//!
//! The service is stateless: each POST carries one JSON-RPC message and needs no session. MCP
//! `2026-07-28` removed sessions, and `2025-06-18` removed batches, so `GET /mcp` and
//! `DELETE /mcp` (session streams and session ends) answer 405. A reply is plain JSON; `rmcp`
//! answers with an SSE stream when a reply holds more than one message.
//!
//! The route guard opens the route and leaves the token's scopes in [`Caller`]. `rmcp` hands the
//! request's HTTP parts to [`McpServer`], which makes a
//! [`PermittedTool`](super::tool::PermittedTool) from those scopes for every tool it runs, so a
//! token never reaches a tool its scopes do not open.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Extension;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use lifefs_core::TokenScope;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::Value;

use super::calls::{ToolFailure, call_tool};
use super::tool::MeetingTool;
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::guard::Caller;

/// In JSON-RPC's range for server-defined errors: the token lacks the tool's scope.
const SCOPE_REFUSED: ErrorCode = ErrorCode(-32001);

/// The MCP service the router mounts at `/mcp`.
pub(crate) type McpService = StreamableHttpService<McpServer, NeverSessionManager>;

/// The meeting tools as an `rmcp` server. `rmcp` makes one per request.
#[derive(Clone)]
pub(crate) struct McpServer {
    app: AppState,
}

/// The service for the router. Host checks stay at `rmcp`'s loopback default: the server
/// listens on loopback only (decision 44). No browser page calls `/mcp`, so a request that
/// carries any `Origin` is refused.
#[must_use]
pub(crate) fn service(app: AppState) -> Arc<McpService> {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .enforce_origin_validation();
    Arc::new(StreamableHttpService::new(
        move || Ok(McpServer { app: app.clone() }),
        Arc::new(NeverSessionManager::default()),
        config,
    ))
}

/// The MCP endpoint for agents. One JSON-RPC message per request; a notification gets 202.
/// Any agent token opens the route: `agent_read` opens the read tools, `agent_control` adds
/// `edit_note`, and `stop_recording` needs `admin` (decision 56). `tools/list` shows only the tools
/// the token's scopes open, and `tools/call` refuses the others with error -32001. The request
/// must accept both `application/json` and `text/event-stream`.
#[utoipa::path(
    post,
    path = "/mcp",
    tag = "mcp",
    security(("bearer" = [])),
    request_body(content = serde_json::Value, description = "One JSON-RPC 2.0 message", content_type = "application/json"),
    responses(
        (status = 200, description = "The JSON-RPC response, as JSON or as an SSE stream of JSON-RPC messages", content((serde_json::Value = "application/json"), (String = "text/event-stream"))),
        (status = 202, description = "A notification or a response was accepted"),
        (status = 400, description = "The MCP-Protocol-Version header names a version this server does not speak"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no agent scope (an ApiError body), or the Host header is not a loopback name, or the request carries an Origin header (a plain text body)", body = ApiError),
        (status = 406, description = "The Accept header lacks application/json or text/event-stream"),
        (status = 413, description = "The body is over 4 MiB"),
        (status = 415, description = "The Content-Type is not application/json, or the body is not one JSON-RPC message, such as a batch or text that is not JSON"),
        (status = 503, description = "The token could not be checked: the database is unreachable", body = ApiError),
    )
)]
pub(crate) async fn mcp(
    Extension(service): Extension<Arc<McpService>>,
    request: Request,
) -> Response {
    service
        .handle(request)
        .await
        .map(axum::body::Body::new)
        .into_response()
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("lifefs", env!("CARGO_PKG_VERSION")))
    }

    /// Only the tools this token may call, so an agent is not offered a tool it will be refused.
    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        let listed = caller_scopes(&context).map(|scopes| {
            let tools = MeetingTool::ALL
                .into_iter()
                .filter(|tool| tool.permits(&scopes))
                .map(|tool| Tool::new(tool.name(), tool.description(), tool.input_schema()))
                .collect();
            ListToolsResult::with_all_items(tools)
        });
        std::future::ready(listed)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let scopes = caller_scopes(&context)?;
        let tool = MeetingTool::from_name(&request.name)
            .ok_or_else(|| ErrorData::invalid_params("Unknown tool.", None))?;
        // The scope check comes before any argument parsing or store call.
        let Some(permitted) = tool.permit(&scopes) else {
            return Err(scope_refused(tool));
        };
        let arguments = Value::Object(request.arguments.unwrap_or_default());
        let outcome = call_tool(&self.app, permitted, &arguments).await;
        Ok(tool_reply(tool, outcome).into())
    }
}

/// The scopes the route guard found for the token of this request.
fn caller_scopes(context: &RequestContext<RoleServer>) -> Result<BTreeSet<TokenScope>, ErrorData> {
    context
        .extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<Caller>())
        .map(|caller| caller.scopes.clone())
        // The guard runs before every request reaches the service; this is a wiring bug.
        .ok_or_else(|| ErrorData::internal_error("The request has no caller.", None))
}

fn scope_refused(tool: MeetingTool) -> ErrorData {
    tracing::warn!(
        tool.name = tool.name(),
        error.kind = "tool_scope_refused",
        "tool call refused"
    );
    ErrorData::new(
        SCOPE_REFUSED,
        format!(
            "The tool {} needs a token with the {} scope.",
            tool.name(),
            tool.needed_scope()
        ),
        None,
    )
}

/// A tool's failure is a tool result with `isError`, not a JSON-RPC error, so the agent sees it.
fn tool_reply(tool: MeetingTool, outcome: Result<Value, ToolFailure>) -> CallToolResult {
    match outcome {
        Ok(view) => {
            tracing::info!(tool.name = tool.name(), "tool call done");
            let mut result = CallToolResult::success(vec![ContentBlock::text(view.to_string())]);
            result.structured_content = Some(view);
            result
        }
        Err(failure) => {
            log_tool_failed(tool, &failure);
            CallToolResult::error(vec![ContentBlock::text(failure.message())])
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
