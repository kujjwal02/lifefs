//! Source connections for the tray's Sources rows, and the copy of a desktop source's reader
//! state that keeps its connection listed (decision 82).

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::{AuthProblem, PullFault, SourceConnection, SourceKind};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::{parse_source, source_kind_schema};
use crate::api_error::{ApiError, ErrorCode, body_refused, path_refused};
use crate::app::AppState;
use crate::call_port::{ConnectionKey, StoredConnection, call_failure};

/// Why a connection needs a sign-in.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthProblemView {
    NotSignedIn,
    Revoked,
    MissingScope,
    ClientRefused,
}

impl From<AuthProblem> for AuthProblemView {
    fn from(problem: AuthProblem) -> Self {
        match problem {
            AuthProblem::NotSignedIn => Self::NotSignedIn,
            AuthProblem::Revoked => Self::Revoked,
            AuthProblem::MissingScope => Self::MissingScope,
            AuthProblem::ClientRefused => Self::ClientRefused,
        }
    }
}

/// A pull failure that clears by itself.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullFaultView {
    Network,
    RateLimited,
    Service,
    Unreadable,
}

/// Core's `SourceConnection`, tagged by `state`. `since` is when the state began.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ConnectionStatus {
    NeedsAuth {
        problem: AuthProblemView,
        since: Timestamp,
    },
    Healthy {
        since: Timestamp,
    },
    /// The last `failures` pulls in a row failed.
    Degraded {
        failures: u32,
        fault: PullFaultView,
        since: Timestamp,
    },
    Paused {
        since: Timestamp,
    },
}

impl From<SourceConnection> for ConnectionStatus {
    fn from(connection: SourceConnection) -> Self {
        match connection {
            SourceConnection::NeedsAuth { problem, since } => Self::NeedsAuth {
                problem: problem.into(),
                since,
            },
            SourceConnection::Healthy { since } => Self::Healthy { since },
            SourceConnection::Degraded {
                fault,
                failures,
                since,
            } => Self::Degraded {
                failures,
                fault: match fault {
                    PullFault::Network => PullFaultView::Network,
                    PullFault::RateLimited => PullFaultView::RateLimited,
                    PullFault::Service => PullFaultView::Service,
                    PullFault::Unreadable => PullFaultView::Unreadable,
                },
                since,
            },
            SourceConnection::Paused { since } => Self::Paused { since },
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SourceConnectionView {
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    /// The account, such as a calendar's email; empty for a source with one connection.
    pub account: String,
    pub status: ConnectionStatus,
    /// When a pull last finished. Absent before the first one.
    pub last_success_at: Option<Timestamp>,
}

impl SourceConnectionView {
    fn new(key: &ConnectionKey, connection: &StoredConnection) -> Self {
        Self {
            source: key.kind,
            account: key.account.clone(),
            status: ConnectionStatus::from(connection.state),
            last_success_at: connection.last_success_at,
        }
    }
}

/// The tray's one-word state of a source, the worst of its connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionName {
    NeedsAuth,
    Degraded,
    Paused,
    Healthy,
}

impl ConnectionName {
    fn of(status: ConnectionStatus) -> Self {
        match status {
            ConnectionStatus::NeedsAuth { .. } => Self::NeedsAuth,
            ConnectionStatus::Degraded { .. } => Self::Degraded,
            ConnectionStatus::Paused { .. } => Self::Paused,
            ConnectionStatus::Healthy { .. } => Self::Healthy,
        }
    }

    /// Higher is worse, so one broken account shows for its source.
    const fn severity(self) -> u8 {
        match self {
            Self::NeedsAuth => 3,
            Self::Degraded => 2,
            Self::Paused => 1,
            Self::Healthy => 0,
        }
    }
}

/// One account's connection of a source, such as one Google account's calendar.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AccountHealthView {
    pub account: String,
    pub connection: ConnectionName,
    /// When a pull for the account last finished. Absent before the first one.
    pub last_synced_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SourceHealthView {
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    /// The worst of the source's connections.
    pub connection: ConnectionName,
    /// The newest finished pull across the source's accounts.
    pub last_synced_at: Option<Timestamp>,
    /// Each account's connection. Empty for a source with one connection and no account.
    pub accounts: Vec<AccountHealthView>,
}

fn source_health(connections: &[(ConnectionKey, StoredConnection)]) -> Vec<SourceHealthView> {
    let mut sources: Vec<SourceHealthView> = Vec::new();
    for (key, stored) in connections {
        let connection = ConnectionName::of(ConnectionStatus::from(stored.state));
        let index = sources
            .iter()
            .position(|view| view.source == key.kind)
            .unwrap_or_else(|| {
                sources.push(SourceHealthView {
                    source: key.kind,
                    connection,
                    last_synced_at: stored.last_success_at,
                    accounts: Vec::new(),
                });
                sources.len() - 1
            });
        let Some(view) = sources.get_mut(index) else {
            continue;
        };
        if connection.severity() > view.connection.severity() {
            view.connection = connection;
        }
        view.last_synced_at = view.last_synced_at.max(stored.last_success_at);
        if !key.account.is_empty() {
            view.accounts.push(AccountHealthView {
                account: key.account.clone(),
                connection,
                last_synced_at: stored.last_success_at,
            });
        }
    }
    sources
}

/// One row per source kind for the tray's Sources list.
#[utoipa::path(
    get,
    path = "/sources/health",
    tag = "sources",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "By source", body = Vec<SourceHealthView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn sources_health(
    State(app): State<AppState>,
) -> Result<Json<Vec<SourceHealthView>>, ApiError> {
    let connections = app.calls.source_connections().await.map_err(call_failure)?;
    Ok(Json(source_health(&connections)))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct SourcePath {
    #[param(schema_with = source_kind_schema, required = true)]
    pub source: String,
}

pub(super) fn source_of(
    path: Result<Path<SourcePath>, PathRejection>,
) -> Result<SourceKind, ApiError> {
    let Path(path) = path.map_err(|rejection| path_refused(&rejection))?;
    parse_source(&path.source)
}

/// Only the sources whose reader runs in the desktop keep a reader state.
fn reader_source(path: Result<Path<SourcePath>, PathRejection>) -> Result<SourceKind, ApiError> {
    let source = source_of(path)?;
    match source {
        SourceKind::Meet | SourceKind::SlackHuddle => Ok(source),
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            Err(ApiError::new(
                ErrorCode::InvalidParams,
                "source keeps no reader state; valid options: meet, slack-huddle",
            ))
        }
    }
}

/// Every source connection, by source kind and account.
#[utoipa::path(
    get,
    path = "/sources",
    tag = "sources",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "By source", body = Vec<SourceConnectionView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn source_connections(
    State(app): State<AppState>,
) -> Result<Json<Vec<SourceConnectionView>>, ApiError> {
    let connections = app.calls.source_connections().await.map_err(call_failure)?;
    Ok(Json(
        connections
            .iter()
            .map(|(key, connection)| SourceConnectionView::new(key, connection))
            .collect(),
    ))
}

/// Store a copy of the source's reader state, replacing the last one. The copy keeps the
/// source's connection listed; the Mac resumes from its own copy. The server keeps the JSON
/// object as sent and never reads inside it.
#[utoipa::path(
    put,
    path = "/sources/{source}/reader-state",
    tag = "sources",
    security(("bearer" = [])),
    params(SourcePath),
    request_body(content = Object, content_type = "application/json"),
    responses(
        (status = 204, description = "Stored"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The source keeps no reader state, or the body is not a JSON object", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn put_reader_state(
    State(app): State<AppState>,
    path: Result<Path<SourcePath>, PathRejection>,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let source = reader_source(path)?;
    let Json(reader_state) = body.map_err(|rejection| body_refused(&rejection))?;
    if !reader_state.is_object() {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "The body must be a JSON object.",
        ));
    }
    app.calls
        .put_reader_state(source, &reader_state)
        .await
        .map_err(call_failure)?;
    Ok(StatusCode::NO_CONTENT)
}
