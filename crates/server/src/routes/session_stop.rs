//! `POST /sessions/{source}/{session_id}/stop`: the Mac menu's Stop of a capture session, for a
//! call the Mac never saw listed because it started while the server was down (decision 118).
//! The Mac sends it, with the press time, once the server answers.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use lifefs_core::SourceKind;
use serde::Deserialize;
use utoipa::IntoParams;

use super::calls::{CallView, StopCallBody};
use super::{checked_key, parse_source, source_kind_schema};
use crate::api_error::{ApiError, ErrorCode, body_refused, path_refused};
use crate::app::AppState;
use crate::call_port::{SessionStop, call_failure};

/// The longest session id: a Meet tab session id or a huddle id is far shorter.
const MAX_SESSION_ID_CHARS: usize = 200;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct SessionPath {
    /// `meet` or `slack-huddle`.
    #[param(schema_with = source_kind_schema, required = true)]
    pub source: String,
    /// The session's stream key: a Meet tab's session id, or the huddle id.
    pub session_id: String,
}

/// A user Stop, at the press time, of the call that held the session at the press, as
/// `POST /calls/{call_id}/stop` with a body does. A split since the press may have moved the
/// session into a later call; that call stays open. The call ends at the press, capped at the
/// server's clock.
#[utoipa::path(
    post,
    path = "/sessions/{source}/{session_id}/stop",
    tag = "calls",
    security(("bearer" = [])),
    params(SessionPath),
    request_body(content = StopCallBody, description = "The press time"),
    responses(
        (
            status = 200,
            description = "The stopped call, with every session the Stop ended",
            body = CallView
        ),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No line of the session has reached the server yet", body = ApiError),
        (status = 422, description = "source is not `meet` or `slack-huddle`, the session id is empty or too long, or the body is not a StopCallBody", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn stop_session(
    State(app): State<AppState>,
    path: Result<Path<SessionPath>, PathRejection>,
    body: Result<Json<StopCallBody>, JsonRejection>,
) -> Result<Json<CallView>, ApiError> {
    let Path(path) = path.map_err(|rejection| path_refused(&rejection))?;
    let source = call_source(&path.source)?;
    checked_key("session_id", &path.session_id, MAX_SESSION_ID_CHARS)?;
    let Json(body) = body.map_err(|rejection| body_refused(&rejection))?;
    let stopped = app
        .calls
        .stop_session(
            source,
            &path.session_id,
            body.stopped_at,
            &app.pipeline_version,
        )
        .await
        .map_err(call_failure)?;
    match stopped {
        SessionStop::Stopped(record) => Ok(Json(CallView::from(&record))),
        SessionStop::NoCall => Err(ApiError::new(
            ErrorCode::NotFound,
            "No line of this session has reached the server yet.",
        )),
    }
}

/// Only the sources whose sessions capture on the Mac have a session Stop.
fn call_source(text: &str) -> Result<SourceKind, ApiError> {
    match parse_source(text)? {
        source @ (SourceKind::Meet | SourceKind::SlackHuddle) => Ok(source),
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            Err(ApiError::new(
                ErrorCode::InvalidParams,
                "source has no capture session; valid options: meet, slack-huddle",
            ))
        }
    }
}
