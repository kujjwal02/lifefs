//! `GET /calls/{call_id}/media`: a call's media record with its manifest and its history, for
//! the player and the meeting page. `POST /media/purge-due`: marks the records whose retention
//! has passed, and lists the records the desktop may delete files for and the copies it must
//! erase (decision 87). `GET /media/purge-kept`: the records whose files the desktop kept, for
//! the Settings list (decision 79).

use std::collections::HashMap;

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::{
    CallFolderName, CallMedia, CallMediaEvent, CaptureEnd, ClosedSet, DriveFileId, PurgeKept,
    VariantArray,
};
use lifefs_settings::MediaRetention;
use serde::{Deserialize, Serialize};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::erase_list::{EraseOrder, PurgeDueReply};
use super::manifest_view::MediaManifestView;
use super::{CallMediaCause, CallMediaRecord, CallMediaTransition, FinalizedFiles, LocalFiles};
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;
use crate::call_port::{CallId, CallStoreError, call_failure};
use crate::routes::closed_set_schema;

fn call_media_schema() -> RefOr<Schema> {
    closed_set_schema::<CallMedia>()
}

fn purge_kept_schema() -> RefOr<Schema> {
    closed_set_schema::<PurgeKept>()
}

/// The `event` of a history row: core's `CallMediaEvent`, or the one migration repair.
fn media_cause_schema() -> RefOr<Schema> {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::Type::String)
        .enum_values(Some(
            CallMediaEvent::VARIANTS
                .iter()
                .map(|event| event.as_str())
                .chain([ARCHIVE_ID_REPAIRED]),
        ))
        .build()
        .into()
}

const ARCHIVE_ID_REPAIRED: &str = "archive_id_repaired";

/// Why the desktop kept the files of a record due for purge, and when it said so.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PurgeKeptView {
    #[schema(schema_with = purge_kept_schema)]
    pub reason: PurgeKept,
    pub kept_at: Timestamp,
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
    /// Due for purge, and the desktop's last purge pass kept the files: the meeting page shows
    /// "Kept on this Mac" with the reason. The next pass tries again.
    Kept {
        marked_at: Timestamp,
        #[serde(flatten)]
        kept: PurgeKeptView,
    },
    Deleted {
        deleted_at: Timestamp,
    },
    /// The meeting was purged, and every copy of its media is to go (decision 93). The files
    /// may still be on the Mac.
    EraseDue {
        requested_at: Timestamp,
    },
    /// The desktop erased the call folder and the Drive folder.
    Erased {
        erased_at: Timestamp,
    },
}

impl From<LocalFiles> for LocalFilesView {
    fn from(local_files: LocalFiles) -> Self {
        match local_files {
            LocalFiles::OnDisk => Self::OnDisk,
            LocalFiles::DeleteDue { marked_at } => Self::DeleteDue { marked_at },
            LocalFiles::Kept {
                marked_at,
                reason,
                kept_at,
            } => Self::Kept {
                marked_at,
                kept: PurgeKeptView { reason, kept_at },
            },
            LocalFiles::Deleted { deleted_at } => Self::Deleted { deleted_at },
            LocalFiles::EraseDue { requested_at } => Self::EraseDue { requested_at },
            LocalFiles::Erased { erased_at } => Self::Erased { erased_at },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CallMediaView {
    pub call_id: Uuid,
    /// The Meet code or the huddle id. With `media_at` it names the call folder's capture.
    pub call_key: String,
    /// The meeting's title, else the call's. Set by `GET /media/purge-kept` only, and absent
    /// when the call has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The end of the capture's last sample: the `at` of the call's media lines.
    #[schema(value_type = String, format = DateTime)]
    pub media_at: CaptureEnd,
    #[schema(schema_with = call_media_schema)]
    pub state: CallMedia,
    /// core's `MediaManifest` plus `segment` per stem file: `files` (role, `relative_path`, bytes,
    /// sha256, `segment`), `duration_ms`, `video`. Absent in state `finalize_failed`, where no file was
    /// written.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub manifest: Option<MediaManifestView>,
    /// Absent until Drive holds a verified copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub drive_folder_id: Option<DriveFileId>,
    /// The name of the call's folder on the Mac. Absent for a record whose finalize line did not
    /// carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub call_folder: Option<CallFolderName>,
    /// Absent in state `finalize_failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finalized_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
    /// When the desktop last put the files back from Drive, by the Mac's clock. The retention
    /// counts from the later of this and `media_at`. Absent when no restore ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored_at: Option<Timestamp>,
    #[serde(flatten)]
    pub local_files: LocalFilesView,
}

impl From<CallMediaRecord> for CallMediaView {
    fn from(record: CallMediaRecord) -> Self {
        let (manifest, finalized_at) = match record.files {
            FinalizedFiles::Failed => (None, None),
            FinalizedFiles::Written {
                manifest,
                finalized_at,
            } => (Some(manifest.into()), Some(finalized_at)),
        };
        Self {
            call_id: record.call_id.as_uuid(),
            call_key: record.call_key,
            title: None,
            media_at: record.media_at,
            state: record.state,
            manifest,
            drive_folder_id: record.drive_folder_id,
            call_folder: record.call_folder,
            finalized_at,
            archived_at: record.archived_at,
            restored_at: record.restored_at,
            local_files: record.local_files.into(),
        }
    }
}

/// One move of a media record.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CallMediaTransitionView {
    pub at: Timestamp,
    #[schema(schema_with = call_media_schema)]
    pub from: CallMedia,
    #[schema(schema_with = call_media_schema)]
    pub to: CallMedia,
    /// core's `CallMediaEvent`, or `archive_id_repaired` for a record a migration moved back to
    /// `finalized` because its Drive folder id was no Drive id.
    #[schema(schema_with = media_cause_schema)]
    pub event: String,
}

impl From<CallMediaTransition> for CallMediaTransitionView {
    fn from(transition: CallMediaTransition) -> Self {
        let event = match transition.cause {
            CallMediaCause::Step(event) => event.as_str(),
            CallMediaCause::ArchiveIdRepaired => ARCHIVE_ID_REPAIRED,
        };
        Self {
            at: transition.at,
            from: transition.from,
            to: transition.to,
            event: event.to_owned(),
        }
    }
}

/// A call's media record with every move it made, oldest first.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CallMediaDetailView {
    #[serde(flatten)]
    pub record: CallMediaView,
    pub transitions: Vec<CallMediaTransitionView>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct CallMediaPath {
    pub call_id: Uuid,
}

/// The call's media record, manifest and history.
#[utoipa::path(
    get,
    path = "/calls/{call_id}/media",
    tag = "media",
    security(("bearer" = [])),
    params(CallMediaPath),
    responses(
        (status = 200, description = "The call's media record", body = CallMediaDetailView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No call has this id, or the desktop reported no finalize for it", body = ApiError),
        (status = 422, description = "call_id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn call_media(
    State(app): State<AppState>,
    path: Result<Path<CallMediaPath>, PathRejection>,
) -> Result<Json<CallMediaDetailView>, ApiError> {
    let Path(path) = path
        .map_err(|_rejected| ApiError::new(ErrorCode::InvalidParams, "call_id must be a UUID."))?;
    let call = CallId::from_uuid(path.call_id);
    let record = app
        .media
        .call_media(call)
        .await
        .map_err(call_failure)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotFound,
                "The call has no media record. The desktop sends one after the finalize job.",
            )
        })?;
    let transitions = app
        .media
        .call_media_transitions(call)
        .await
        .map_err(call_failure)?;
    Ok(Json(CallMediaDetailView {
        record: record.into(),
        transitions: transitions.into_iter().map(Into::into).collect(),
    }))
}

/// `POST /media/purge-due` body: the desktop's retention setting.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PurgeDueRequest {
    /// The desktop's `media_retention_days`, from 1 to 3650 (decision 84).
    #[schema(value_type = u32, minimum = 1, maximum = 3650)]
    pub retention_days: MediaRetention,
}

/// Marks every `archived` record whose capture ended, and whose last restore happened,
/// `retention_days` ago or longer as due for purge, then lists the records due whose delete the
/// desktop has not reported, and the copies the desktop must erase. Marks nothing and lists no
/// record while `media.purge_enabled` is off, also for a record marked before the switch went
/// off: off means no file is deleted for the retention. A repeat with the same days marks nothing
/// new. It is a POST because the mark moves records.
#[utoipa::path(
    post,
    path = "/media/purge-due",
    tag = "media",
    security(("bearer" = [])),
    request_body = PurgeDueRequest,
    responses(
        (status = 200, description = "Records the desktop may delete files for, and copies it must erase", body = PurgeDueReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The body is no JSON object with retention_days from 1 to 3650", body = ApiError),
        (status = 503, description = "The database or the settings cannot be read", body = ApiError),
    )
)]
pub async fn media_purge_due(
    State(app): State<AppState>,
    request: Result<Json<PurgeDueRequest>, JsonRejection>,
) -> Result<Json<PurgeDueReply>, ApiError> {
    let Json(request) = request.map_err(|rejection| {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!(
                "The body needs a JSON object whose `retention_days` is a whole number of days \
                 from {} to {}. {}",
                MediaRetention::MIN_DAYS,
                MediaRetention::MAX_DAYS,
                body_refused(&rejection).message
            ),
        )
    })?;
    let records = if purge_enabled(&app).await? {
        let sweep = app
            .media
            .mark_media_purge_due(request.retention_days)
            .await
            .map_err(call_failure)?;
        if !sweep.marked.is_empty() {
            log_marked(sweep.marked.len());
        }
        app.media.media_purge_due().await.map_err(call_failure)?
    } else {
        Vec::new()
    };
    let media_erases = app.media.media_erase_due().await.map_err(call_failure)?;
    let stray_stems = app.media.stray_stems_erases().await.map_err(call_failure)?;
    // A voice list that cannot be read must not hold up the purge or a meeting's erase.
    let voice_erases = app
        .media
        .desktop_voice_erases()
        .await
        .unwrap_or_else(|failure| {
            log_voice_erases_unread(failure);
            Vec::new()
        });
    Ok(Json(PurgeDueReply {
        records: records.into_iter().map(CallMediaView::from).collect(),
        erase: media_erases
            .into_iter()
            .map(EraseOrder::from)
            .chain(stray_stems.into_iter().map(EraseOrder::from))
            .chain(voice_erases.into_iter().map(EraseOrder::from))
            .collect(),
    }))
}

/// The records due for purge whose files the desktop kept, oldest first, for the Settings list
/// of refused purges (decision 79). Retry runs the desktop's purge pass again. Empty while
/// `media.purge_enabled` is off.
#[utoipa::path(
    get,
    path = "/media/purge-kept",
    tag = "media",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Records whose files the desktop kept", body = Vec<CallMediaView>),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database or the settings cannot be read", body = ApiError),
    )
)]
pub async fn media_purge_kept(
    State(app): State<AppState>,
) -> Result<Json<Vec<CallMediaView>>, ApiError> {
    if !purge_enabled(&app).await? {
        return Ok(Json(Vec::new()));
    }
    let records = app.media.media_purge_kept().await.map_err(call_failure)?;
    let call_ids: Vec<CallId> = records.iter().map(|record| record.call_id).collect();
    let mut titles: HashMap<CallId, String> = app
        .media
        .call_titles(&call_ids)
        .await
        .map_err(call_failure)?
        .into_iter()
        .collect();
    let views = records
        .into_iter()
        .map(|record| {
            let title = titles.remove(&record.call_id);
            CallMediaView {
                title,
                ..CallMediaView::from(record)
            }
        })
        .collect();
    Ok(Json(views))
}

async fn purge_enabled(app: &AppState) -> Result<bool, ApiError> {
    let settings = app.settings.settings().await.map_err(|_unreadable| {
        // The desktop asks again on its next pass.
        ApiError::new(ErrorCode::Unavailable, "The settings cannot be read.")
    })?;
    Ok(settings.media.purge_enabled)
}

fn log_voice_erases_unread(failure: CallStoreError) {
    tracing::warn!(
        error.kind = failure.kind(),
        "the redacted voices could not be read; the purge-due reply leaves them out this time"
    );
}

fn log_marked(count: usize) {
    tracing::info!(
        call.count = count,
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(CallMedia::PurgeDue),
        "call media marked due for purge"
    );
}
