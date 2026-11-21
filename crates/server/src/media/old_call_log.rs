//! `POST /media/old-call-logs/erased`: the desktop's report that it deleted a purged imported
//! meeting's raw call log from the old meeting-capture app's data folder (decision 96). The
//! purge-due reply lists the log until this report arrives, and the meeting purge waits for it.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use lifefs_core::MeetingId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::OldCallLogReport;
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;
use crate::call_port::call_failure;

/// `POST /media/old-call-logs/erased` body.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OldCallLogErasedRequest {
    /// The `meeting_id` of the `old_call_log` erase order.
    pub meeting_id: Uuid,
}

/// What the report changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OldCallLogErasedOutcome {
    /// The log is no longer listed, and the meeting purge goes on at its next sweep.
    Recorded,
    /// No listed log has that meeting id, such as after an earlier report.
    NotListed,
}

/// `POST /media/old-call-logs/erased` reply.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OldCallLogErasedReply {
    pub outcome: OldCallLogErasedOutcome,
}

/// Records that the desktop deleted the listed raw call log of `meeting_id`. A repeat, or a
/// meeting with no listed log, changes nothing.
#[utoipa::path(
    post,
    path = "/media/old-call-logs/erased",
    tag = "media",
    security(("bearer" = [])),
    request_body = OldCallLogErasedRequest,
    responses(
        (status = 200, description = "Whether the report took the log off the erase list", body = OldCallLogErasedReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The body is no JSON object with a meeting_id UUID", body = ApiError),
        (status = 503, description = "The database cannot be read", body = ApiError),
    )
)]
pub async fn old_call_log_erased(
    State(app): State<AppState>,
    request: Result<Json<OldCallLogErasedRequest>, JsonRejection>,
) -> Result<Json<OldCallLogErasedReply>, ApiError> {
    let Json(request) = request.map_err(|rejection| {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!(
                "The body needs a JSON object whose `meeting_id` is a UUID. {}",
                body_refused(&rejection).message
            ),
        )
    })?;
    let report = app
        .media
        .confirm_old_call_log_erased(MeetingId::from_uuid(request.meeting_id))
        .await
        .map_err(call_failure)?;
    let outcome = match report {
        OldCallLogReport::Recorded => {
            tracing::info!(
                meeting.id = %request.meeting_id,
                "the desktop deleted a purged meeting's old call log"
            );
            OldCallLogErasedOutcome::Recorded
        }
        OldCallLogReport::NotListed => OldCallLogErasedOutcome::NotListed,
    };
    Ok(Json(OldCallLogErasedReply { outcome }))
}
