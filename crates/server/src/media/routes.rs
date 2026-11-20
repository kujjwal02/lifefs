//! `GET /calls/{call_id}/media`: a call's media record with its manifest, for the player and
//! the meeting page. `GET /media/purge-due`: the records the desktop may delete files for.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::{CallFolderName, CallMedia, MediaManifest};
use serde::{Deserialize, Serialize};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{CallMediaRecord, LocalFiles};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::{CallId, call_failure};
use crate::routes::closed_set_schema;

fn call_media_schema() -> RefOr<Schema> {
    closed_set_schema::<CallMedia>()
}

/// Whether the call's media files are on the Mac.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "local_files", rename_all = "snake_case")]
pub enum LocalFilesView {
    OnDisk,
    /// The server marked the record due for purge; the desktop has not reported the delete.
    DeleteDue {
        marked_at: Timestamp,
    },
    Deleted {
        deleted_at: Timestamp,
    },
}

impl From<LocalFiles> for LocalFilesView {
    fn from(local_files: LocalFiles) -> Self {
        match local_files {
            LocalFiles::OnDisk => Self::OnDisk,
            LocalFiles::DeleteDue { marked_at } => Self::DeleteDue { marked_at },
            LocalFiles::Deleted { deleted_at } => Self::Deleted { deleted_at },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CallMediaView {
    pub call_id: Uuid,
    /// The Meet code or the huddle id. With `media_at` it names the call folder's capture.
    pub call_key: String,
    /// The end of the capture's last sample: the `at` of the call's media lines.
    pub media_at: Timestamp,
    #[schema(schema_with = call_media_schema)]
    pub state: CallMedia,
    /// core's `MediaManifest`: `files` (role, `relative_path`, bytes, sha256), `duration_ms`,
    /// `video`.
    #[schema(value_type = Object)]
    pub manifest: MediaManifest,
    /// Absent until Drive holds a verified copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive_folder_id: Option<String>,
    /// The name of the call's folder on the Mac. Absent for a record whose finalize line did not
    /// carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub call_folder: Option<CallFolderName>,
    pub finalized_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
    #[serde(flatten)]
    pub local_files: LocalFilesView,
}

impl From<CallMediaRecord> for CallMediaView {
    fn from(record: CallMediaRecord) -> Self {
        Self {
            call_id: record.call_id.as_uuid(),
            call_key: record.call_key,
            media_at: record.media_at,
            state: record.state,
            manifest: record.manifest,
            drive_folder_id: record.drive_folder_id,
            call_folder: record.call_folder,
            finalized_at: record.finalized_at,
            archived_at: record.archived_at,
            local_files: record.local_files.into(),
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct CallMediaPath {
    pub call_id: Uuid,
}

/// The call's media record and manifest.
#[utoipa::path(
    get,
    path = "/calls/{call_id}/media",
    tag = "media",
    security(("bearer" = [])),
    params(CallMediaPath),
    responses(
        (status = 200, description = "The call's media record", body = CallMediaView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No call has this id, or it has no finalized media", body = ApiError),
        (status = 422, description = "call_id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn call_media(
    State(app): State<AppState>,
    path: Result<Path<CallMediaPath>, PathRejection>,
) -> Result<Json<CallMediaView>, ApiError> {
    let Path(path) = path
        .map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, "call_id must be a UUID."))?;
    let record = app
        .media
        .call_media(CallId::from_uuid(path.call_id))
        .await
        .map_err(call_failure)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotFound,
                "The call has no finalized media. The desktop sends it after the finalize job.",
            )
        })?;
    Ok(Json(record.into()))
}

/// The records marked due for purge whose delete the desktop has not reported, oldest first.
/// Each is in state `purged` with a verified Drive copy. Empty while `media.purge_enabled` is
/// off, also for a record marked before the switch went off: off means no file is deleted.
#[utoipa::path(
    get,
    path = "/media/purge-due",
    tag = "media",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Records the desktop may delete files for", body = Vec<CallMediaView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn media_purge_due(
    State(app): State<AppState>,
) -> Result<Json<Vec<CallMediaView>>, ApiError> {
    let settings = app.settings.settings().await.map_err(|_unreadable| {
        // Unreadable settings count as off; the desktop asks again later.
        ApiError::new(ErrorCode::Unavailable, "The settings cannot be read.")
    })?;
    if !settings.media.purge_enabled {
        return Ok(Json(Vec::new()));
    }
    let records = app.media.media_purge_due().await.map_err(call_failure)?;
    Ok(Json(records.into_iter().map(CallMediaView::from).collect()))
}
