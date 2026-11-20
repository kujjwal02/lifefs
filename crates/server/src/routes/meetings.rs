//! The meeting library: `GET /meetings`, `GET /meetings/{meeting_id}`, its transcript pages and
//! `DELETE /meetings/{meeting_id}` with its undo. The reply shapes are in [`super::meeting_views`].

use axum::Json;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use lifefs_core::{CallFolderName, MeetingId};
use lifefs_store::{MeetingDeletion, MeetingListQuery, MeetingRestoreOutcome};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use super::meeting_views::{
    MeetingDetailView, MeetingListView, MeetingSummaryView, TranscriptPageView, line_view,
    summary_view,
};
use super::notes;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::guard::store_failure;
use crate::store_port::StoreError;

const MAX_TITLE_TEXT_CHARS: usize = 256;
const DEFAULT_MEETING_LIMIT: u16 = 50;
const MAX_MEETING_LIMIT: u16 = 200;
const DEFAULT_LINE_LIMIT: u16 = 200;
const MAX_LINE_LIMIT: u16 = 1000;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct MeetingKey {
    /// The meeting's id.
    pub meeting_id: Uuid,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct CallFolderKey {
    /// The name of the call's folder on the Mac: one folder name, never a path.
    pub folder: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MeetingListParams {
    /// Keeps meetings whose title holds this text, any case. Up to 256 characters.
    pub q: Option<String>,
    /// Most meetings to return, 1 to 200. Default 50.
    pub limit: Option<u16>,
    /// Meetings to skip, newest first. Default 0.
    pub offset: Option<u32>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TranscriptParams {
    /// The `seq` of the first line. Default 0.
    pub offset: Option<u32>,
    /// Most lines to return, 1 to 1000. Default 200.
    pub limit: Option<u16>,
}

pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidParams, message)
}

pub(crate) fn no_such_meeting() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "No such meeting.")
}

pub(crate) fn library_failure(error: lifefs_store::Error) -> ApiError {
    store_failure(StoreError::from(error))
}

pub(crate) fn meeting_id(
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<MeetingId, ApiError> {
    let Path(key) = path.map_err(|_rejection| invalid("meeting_id must be a UUID."))?;
    Ok(MeetingId::from_uuid(key.meeting_id))
}

fn checked_limit(limit: Option<u16>, default: u16, max: u16) -> Result<u32, ApiError> {
    let limit = limit.unwrap_or(default);
    if !(1..=max).contains(&limit) {
        return Err(invalid(format!("limit must be 1 to {max}.")));
    }
    Ok(u32::from(limit))
}

fn list_query(params: MeetingListParams) -> Result<MeetingListQuery, ApiError> {
    let title_text = params
        .q
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    if title_text
        .as_ref()
        .is_some_and(|text| text.chars().count() > MAX_TITLE_TEXT_CHARS)
    {
        return Err(invalid(format!(
            "q must be at most {MAX_TITLE_TEXT_CHARS} characters."
        )));
    }
    Ok(MeetingListQuery {
        title_text,
        limit: checked_limit(params.limit, DEFAULT_MEETING_LIMIT, MAX_MEETING_LIMIT)?,
        offset: params.offset.unwrap_or(0),
    })
}

/// Meetings, newest first. Deleted meetings are left out.
#[utoipa::path(
    get,
    path = "/meetings",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingListParams),
    responses(
        (status = 200, description = "One page of meetings", body = MeetingListView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn list_meetings(
    State(app): State<AppState>,
    query: Result<Query<MeetingListParams>, QueryRejection>,
) -> Result<Json<MeetingListView>, ApiError> {
    let Query(params) = query.map_err(|_rejection| {
        invalid("The query takes q, limit and offset; limit and offset are whole numbers.")
    })?;
    let page = app
        .library
        .list_meetings(&list_query(params)?)
        .await
        .map_err(library_failure)?;
    Ok(Json(MeetingListView {
        meetings: page.meetings.into_iter().map(summary_view).collect(),
        total_count: page.total_count,
    }))
}

/// One meeting with its attendees, note and media state.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The meeting", body = MeetingDetailView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_meeting(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<MeetingDetailView>, ApiError> {
    detail_view(&app, meeting_id(path)?).await.map(Json)
}

/// The meeting of the call whose folder on the Mac has this name. A media link carries the name.
#[utoipa::path(
    get,
    path = "/meetings/by-call-folder/{folder}",
    tag = "meetings",
    security(("bearer" = [])),
    params(CallFolderKey),
    responses(
        (status = 200, description = "The meeting", body = MeetingDetailView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn meeting_by_call_folder(
    State(app): State<AppState>,
    path: Result<Path<CallFolderKey>, PathRejection>,
) -> Result<Json<MeetingDetailView>, ApiError> {
    let Path(key) = path.map_err(|_rejection| invalid("folder must be one folder name."))?;
    let folder = CallFolderName::parse(&key.folder).map_err(|error| invalid(error.to_string()))?;
    let meeting = app
        .library
        .meeting_of_call_folder(&folder)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    detail_view(&app, meeting).await.map(Json)
}

async fn detail_view(app: &AppState, meeting: MeetingId) -> Result<MeetingDetailView, ApiError> {
    let detail = app
        .library
        .meeting_detail(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    let note = notes::current_note(app, meeting, detail.note_path.as_deref()).await?;
    let call_id = detail.summary.call;
    let call_folder = detail.summary.call_folder.clone();
    // A note seeded by this request has a revision the summary read before it.
    let meeting = MeetingSummaryView {
        note_revision: note.as_ref().map(|note| note.revision),
        ..summary_view(detail.summary)
    };
    let note = match note {
        Some(note) => Some(notes::note_view(app, note).await?),
        None => None,
    };
    Ok(MeetingDetailView {
        ended_at: meeting.ended_at,
        attendees: meeting.attendees.clone(),
        note,
        media: meeting.media,
        call_id,
        call_folder,
        meeting,
    })
}

/// One page of the meeting's transcript, in `seq` order.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/transcript",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey, TranscriptParams),
    responses(
        (status = 200, description = "Transcript lines", body = TranscriptPageView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting", body = ApiError),
        (status = 422, description = "A parameter is invalid", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn meeting_transcript(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
    query: Result<Query<TranscriptParams>, QueryRejection>,
) -> Result<Json<TranscriptPageView>, ApiError> {
    let meeting = meeting_id(path)?;
    let Query(params) = query
        .map_err(|_rejection| invalid("The query takes offset and limit as whole numbers."))?;
    let offset = params.offset.unwrap_or(0);
    let limit = checked_limit(params.limit, DEFAULT_LINE_LIMIT, MAX_LINE_LIMIT)?;
    let page = app
        .library
        .transcript_page(meeting, offset, limit)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    Ok(Json(TranscriptPageView {
        lines: page.lines.into_iter().map(line_view).collect(),
        offset,
        total_lines: page.total_lines,
    }))
}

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
        MeetingDeletion::Deleted => Ok(StatusCode::NO_CONTENT),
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
