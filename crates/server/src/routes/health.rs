//! `GET /health`: the server version, start time and database reach.

use axum::Json;
use axum::extract::State;
use jiff::Timestamp;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::ApiError;
use crate::app::AppState;
use crate::guard::store_failure;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseReach {
    Reachable,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Health {
    /// The server's crate version.
    pub version: &'static str,
    /// When this process started, UTC.
    pub started_at: Timestamp,
    pub database: DatabaseReach,
}

/// Health of the server and its database. Any valid token opens it.
#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The server and its database work", body = Health),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn health(State(app): State<AppState>) -> Result<Json<Health>, ApiError> {
    app.store.check_reachable().await.map_err(store_failure)?;
    Ok(Json(Health {
        version: env!("CARGO_PKG_VERSION"),
        started_at: app.started_at,
        database: DatabaseReach::Reachable,
    }))
}
