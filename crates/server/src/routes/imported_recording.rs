//! `GET /meetings/{meeting_id}/imported-recording`: the playable files of a meeting imported from
//! meeting-capture, for the player. The import's media index is frozen, so the reply has no
//! history. A file on the Mac plays from the app's calls folder under its call folder name; a
//! file only on Drive has a link that opens the Drive copy, unless mc recorded an id that is no
//! Drive id: then the copy can be neither streamed nor opened.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use lifefs_store::{
    ImportedDriveCopy, ImportedFile, ImportedFileKind, ImportedPlace, ImportedRecording,
};
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::routes::meetings::{MeetingKey, library_failure, meeting_id};

/// What one imported file holds. The names are core's `MediaRole` names.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportedRoleView {
    CallVideo,
    LocalStem,
    RemoteStem,
}

/// Where one imported file is. `drive_url` opens the Drive copy in a browser. The `_unreadable`
/// kinds name a Drive copy whose id mc recorded wrongly: Open in Drive is unavailable for it.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportedPlaceView {
    /// In the app's calls folder, after the clone of mc's call folders.
    Mac,
    Drive {
        drive_url: String,
    },
    MacAndDrive {
        drive_url: String,
    },
    DriveUnreadable,
    MacAndDriveUnreadable,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ImportedFileView {
    pub role: ImportedRoleView,
    /// Under the call folder, `/`-separated.
    pub relative_path: String,
    /// A stem file's segment, counted from 1. Absent for the call video.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<u32>,
    pub place: ImportedPlaceView,
}

/// An imported meeting's recording. The files are under the meeting's `call_folder`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ImportedRecordingView {
    pub files: Vec<ImportedFileView>,
}

impl From<ImportedRecording> for ImportedRecordingView {
    fn from(recording: ImportedRecording) -> Self {
        Self {
            files: recording.files.into_iter().map(file_view).collect(),
        }
    }
}

fn file_view(file: ImportedFile) -> ImportedFileView {
    let (role, segment) = match file.kind {
        ImportedFileKind::CallVideo => (ImportedRoleView::CallVideo, None),
        ImportedFileKind::LocalStem { segment } => (ImportedRoleView::LocalStem, Some(segment)),
        ImportedFileKind::RemoteStem { segment } => (ImportedRoleView::RemoteStem, Some(segment)),
    };
    ImportedFileView {
        role,
        relative_path: file.relative_path.as_str().to_owned(),
        segment,
        place: match file.place {
            ImportedPlace::Mac => ImportedPlaceView::Mac,
            ImportedPlace::Drive(ImportedDriveCopy::Linked(link)) => ImportedPlaceView::Drive {
                drive_url: link.open_url,
            },
            ImportedPlace::MacAndDrive(ImportedDriveCopy::Linked(link)) => {
                ImportedPlaceView::MacAndDrive {
                    drive_url: link.open_url,
                }
            }
            ImportedPlace::Drive(ImportedDriveCopy::IdUnreadable) => {
                ImportedPlaceView::DriveUnreadable
            }
            ImportedPlace::MacAndDrive(ImportedDriveCopy::IdUnreadable) => {
                ImportedPlaceView::MacAndDriveUnreadable
            }
        },
    }
}

/// The playable files of a meeting imported from meeting-capture.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/imported-recording",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The imported meeting's recording", body = ImportedRecordingView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No such meeting, or it is not imported, or its import listed no playable file", body = ApiError),
        (status = 422, description = "meeting_id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn imported_recording(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<ImportedRecordingView>, ApiError> {
    let meeting = meeting_id(path)?;
    let recording = app
        .library
        .imported_recording(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotFound,
                "The meeting has no imported recording.",
            )
        })?;
    Ok(Json(recording.into()))
}
