//! `POST /meetings/{meeting_id}/export`: writes the note's newest revision as a markdown file in
//! the `exports` folder under the notes folder, and records the file.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::MeetingId;
use lifefs_meetings::notes_folder;
use lifefs_projector::{export_file_name, write_export};
use lifefs_settings::ShownZone;
use lifefs_store::{NewProjectionFile, ProjectionFile};
use serde::Serialize;
use utoipa::ToSchema;

use super::meetings::{MeetingKey, library_failure, meeting_id, no_such_meeting};
use super::notes;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

const EXPORT_FOLDER_NAME: &str = "exports";

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ExportView {
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    pub note_revision: u32,
    /// Absolute path on the server.
    pub file_path: String,
    /// Hex SHA-256 of the file.
    pub file_sha256: String,
    pub file_bytes: u64,
    pub exported_at: Timestamp,
}

fn export_failure(kind: &'static str) -> ApiError {
    tracing::warn!(error.kind = kind, "note export failed");
    ApiError::new(
        ErrorCode::Internal,
        "The export failed. The server log has the kind.",
    )
}

/// Export the meeting's note as a markdown file.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/export",
    tag = "meetings",
    security(("bearer" = [])),
    params(MeetingKey),
    responses(
        (status = 200, description = "The written file", body = ExportView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token lacks the scope", body = ApiError),
        (status = 404, description = "No such meeting, or it has no note", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn export_note(
    State(app): State<AppState>,
    path: Result<Path<MeetingKey>, PathRejection>,
) -> Result<Json<ExportView>, ApiError> {
    let meeting = meeting_id(path)?;
    let detail = app
        .library
        .meeting_detail(meeting)
        .await
        .map_err(library_failure)?
        .ok_or_else(no_such_meeting)?;
    let note = notes::note_of(&app, meeting).await?;
    let settings = app
        .settings
        .settings()
        .await
        .map_err(|_| export_failure("settings"))?;
    let zone = ShownZone::parse("time_zone", settings.time_zone_in_effect())
        .map_err(|_| export_failure("time_zone"))?;
    let folder = notes_folder(&settings)
        .ok_or_else(|| export_failure("no_notes_folder"))?
        .join(EXPORT_FOLDER_NAME);
    let file_name = export_file_name(
        detail.summary.title.as_deref(),
        detail.summary.started_at,
        zone.zone(),
        meeting,
        note.revision,
    );
    let markdown = note.markdown;
    // File writes and the folder sync block; keep them off the request workers.
    let exported =
        tokio::task::spawn_blocking(move || write_export(&folder, &file_name, &markdown))
            .await
            .map_err(|_| export_failure("write_task"))?
            .map_err(|_| export_failure("write_file"))?;
    let recorded = app
        .library
        .record_projection_file(&NewProjectionFile {
            meeting,
            note_revision: note.revision,
            file_path: exported.path.to_string_lossy().into_owned(),
            file_sha256: exported.sha256_hex,
            file_bytes: exported.bytes,
        })
        .await
        .map_err(library_failure)?;
    Ok(Json(export_view(recorded)))
}

fn export_view(file: ProjectionFile) -> ExportView {
    ExportView {
        meeting_id: file.meeting,
        note_revision: file.note_revision,
        file_path: file.file_path,
        file_sha256: file.file_sha256,
        file_bytes: file.file_bytes,
        exported_at: file.exported_at,
    }
}
