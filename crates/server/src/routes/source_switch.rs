//! The tray's Pause and Resume on a source. The server stores the switch on the source's
//! connections; the desktop reads it from `GET /sources` and stops its reader and its uploads for
//! that source meanwhile.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::SourceConnectionEvent;

use super::sources::{SourcePath, source_of};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;

/// Pause every connection of a source. Pausing a paused source changes nothing.
#[utoipa::path(
    post,
    path = "/sources/{source}/pause",
    tag = "sources",
    security(("bearer" = [])),
    params(SourcePath),
    responses(
        (status = 204, description = "Paused"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "The source has no connection to pause", body = ApiError),
        (status = 422, description = "Not a source kind", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn pause_source(
    State(app): State<AppState>,
    path: Result<Path<SourcePath>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let event = SourceConnectionEvent::PauseRequested {
        at: Timestamp::now(),
    };
    switch(&app, path, &event).await
}

/// Resume every connection of a source. Resuming a source that is not paused changes nothing.
#[utoipa::path(
    post,
    path = "/sources/{source}/resume",
    tag = "sources",
    security(("bearer" = [])),
    params(SourcePath),
    responses(
        (status = 204, description = "Resumed"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "The source has no connection to resume", body = ApiError),
        (status = 422, description = "Not a source kind", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn resume_source(
    State(app): State<AppState>,
    path: Result<Path<SourcePath>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let event = SourceConnectionEvent::ResumeRequested {
        at: Timestamp::now(),
    };
    switch(&app, path, &event).await
}

async fn switch(
    app: &AppState,
    path: Result<Path<SourcePath>, PathRejection>,
    event: &SourceConnectionEvent,
) -> Result<StatusCode, ApiError> {
    let source = source_of(path)?;
    let touched = app
        .calls
        .switch_source(source, event)
        .await
        .map_err(call_failure)?;
    if touched == 0 {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "This source has no connection. Sign in to it first.",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
