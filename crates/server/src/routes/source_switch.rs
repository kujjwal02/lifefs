//! The tray's Pause and Resume on a source. The server stores the switch on the source's
//! connections and in its switch log, which intake reads to withhold content captured in a pause.
//! The desktop pauses its own gates first and may tell the server late, so a pause carries the
//! time the user made it. Call audio has no switch (decision 61), so its routes refuse it.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{SourceConnectionEvent, SourceKind};
use serde::Deserialize;
use utoipa::ToSchema;

use super::sources::{SourcePath, source_of};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::call_failure;

// The Mac and the server clocks may differ by this much; a pause further ahead is a wrong clock.
const MAX_CLOCK_AHEAD: SignedDuration = SignedDuration::from_mins(5);

/// When the user paused. A desktop that could not reach the server tells it later, with the
/// time of the click.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PauseRequest {
    /// UTC. Absent means now.
    pub at: Option<Timestamp>,
}

/// Pause every connection of a source. Pausing a paused source changes nothing.
#[utoipa::path(
    post,
    path = "/sources/{source}/pause",
    tag = "sources",
    security(("bearer" = [])),
    params(SourcePath),
    request_body(content = Option<PauseRequest>, content_type = "application/json"),
    responses(
        (status = 204, description = "Paused"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "The source has no connection to pause", body = ApiError),
        (status = 422, description = "Not a source kind, `call-audio`, or `at` is not a time or is ahead of the server's clock", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn pause_source(
    State(app): State<AppState>,
    path: Result<Path<SourcePath>, PathRejection>,
    request: Result<Option<Json<PauseRequest>>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let request = request
        .map_err(|rejection| ApiError::new(ErrorCode::InvalidParams, rejection.body_text()))?;
    let now = Timestamp::now();
    let at = request.and_then(|Json(request)| request.at).unwrap_or(now);
    if at.duration_since(now) > MAX_CLOCK_AHEAD {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "body field `at` is more than 5 minutes ahead of the server's clock",
        ));
    }
    switch(&app, path, &SourceConnectionEvent::PauseRequested { at }).await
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
        (status = 422, description = "Not a source kind, or `call-audio`", body = ApiError),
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
    match source {
        SourceKind::CallAudio => {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                "path field `source`: call-audio has no switch of its own. It follows the pause \
                 of its call's source, meet or slack-huddle.",
            ));
        }
        SourceKind::Meet
        | SourceKind::SlackHuddle
        | SourceKind::GoogleCalendar
        | SourceKind::McLegacy => {}
    }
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
