//! The meeting library writes: `DELETE /meetings/{meeting_id}` with its undo, and
//! `PATCH /meetings/{meeting_id}` for the owner's title.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use lifefs_store::{MeetingDeletion, MeetingRestoreOutcome, UserTitleOutcome};
use serde::Deserialize;
use utoipa::ToSchema;

use super::meetings::{
    MAX_TITLE_TEXT_CHARS, MeetingKey, invalid, library_failure, meeting_id, no_such_meeting,
};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// Deletes a meeting from the library: it is hidden at once and its jobs stop. Refused while its
/// call is live. `POST /meetings/{meeting_id}/restore` undoes it for 30 days; then a purge
/// erases its transcript, notes, note file, exports, observation content and media.
#[utoipa::path(
    delete,
    path = "/meetings/{meeting_id}",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 204, description = "Deleted; the undo window is 30 days"),
        (status = 409, description = "The call is live", body = ApiError),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn delete_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let meeting = meeting_id(path)?;
    let deletion = app
        .library
        .delete_meeting(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    match deletion {
        MeetingDeletion::Deleted => {
            // A deleted meeting gets no stream: a player on it stops at its next range.
            app.drive_stream.revoke_meeting(meeting);
            Ok(StatusCode::NO_CONTENT)
        }
        MeetingDeletion::RefusedLive => Err(ApiError::new(
            ErrorCode::Conflict,
            "The call is live. Stop it, then delete the meeting.",
        )),
    }
}

/// Undoes a delete within its 30 days. Jobs the delete stopped stay cancelled until a retry.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/restore",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 204, description = "The library shows the meeting again"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such deleted meeting", body = ApiError),
        (status = 409, description = "The undo window is over; the content is erased", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn restore_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let meeting = meeting_id(path)?;
    let restore = app
        .library
        .restore_meeting(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "No such deleted meeting."))?;
    match restore {
        MeetingRestoreOutcome::Restored => Ok(StatusCode::NO_CONTENT),
        MeetingRestoreOutcome::Erased => Err(ApiError::new(
            ErrorCode::Conflict,
            "The undo window is over. The meeting's content is erased.",
        )),
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MeetingRename {
    /// The owner's title, 1 to 256 characters after trimming. No later step replaces it.
    pub title: String,
}

/// Sets the owner's title. The library and search show it at once, and the note from a render
/// the server queues.
#[utoipa::path(
    patch,
    path = "/meetings/{meeting_id}",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    request_body = MeetingRename,
    responses(
        (status = 204, description = "The title is stored"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "The body is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn rename_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
    body: Result<Json<MeetingRename>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let meeting = meeting_id(path)?;
    // A fixed text: the rejection's own can quote the body, which is the title.
    let Json(request) =
        body.map_err(|_rejection| invalid("The body must be JSON with title only."))?;
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_TEXT_CHARS {
        return Err(invalid(format!(
            "title must be 1 to {MAX_TITLE_TEXT_CHARS} characters."
        )));
    }
    match app
        .library
        .set_user_title(meeting, title)
        .await
        .map_err(library_failure)?
    {
        UserTitleOutcome::Stored => Ok(StatusCode::NO_CONTENT),
        UserTitleOutcome::NoMeeting => Err(no_such_meeting()),
    }
}
