//! Pause and Resume of a cloud source, such as Google Calendar: a paused source is not pulled.
//! The Mac owns the pause of Meet and Slack huddles, since their calls start there (decision 72),
//! and call audio follows the calls the Mac records, so these routes refuse all three.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceConnectionEvent, SourceKind};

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
        (status = 422, description = "Not a source kind, or a source the server does not pause: `meet` or `slack-huddle` (the Mac pauses them), or `call-audio` (it follows the calls)", body = ApiError),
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
    apply_pause(&app, path, &event).await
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
        (status = 422, description = "Not a source kind, or a source the server does not pause: `meet` or `slack-huddle` (the Mac pauses them), or `call-audio` (it follows the calls)", body = ApiError),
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
    apply_pause(&app, path, &event).await
}

async fn apply_pause(
    app: &AppState,
    path: Result<Path<SourcePath>, PathRejection>,
    event: &SourceConnectionEvent,
) -> Result<StatusCode, ApiError> {
    let source = source_of(path)?;
    match source {
        SourceKind::Meet | SourceKind::SlackHuddle => {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                format!(
                    "path field `source`: {} is paused in the desktop app on the Mac that records \
                     it. The server pauses google-calendar and mc-legacy.",
                    source.as_str()
                ),
            ));
        }
        SourceKind::CallAudio => {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                "path field `source`: call-audio has no pause of its own; it follows the Meet and \
                 slack-huddle calls the Mac records. The server pauses google-calendar and \
                 mc-legacy.",
            ));
        }
        SourceKind::GoogleCalendar | SourceKind::McLegacy => {}
    }
    let touched = app
        .calls
        .apply_source_pause(source, event)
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
