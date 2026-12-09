//! `GET /calls/{call_id}/media`: a call's media record with its manifest and its history, for
//! the player and the meeting page. The purge routes are in `purge_routes`.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::{
    CallFolderName, CallMedia, CallMediaEvent, CaptureEnd, ClosedSet, DriveFileId, FragmentsKept,
    GoogleEmail, PurgeKept, VariantArray,
};
use serde::{Deserialize, Serialize};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::manifest_view::MediaManifestView;
use super::{
    CallMediaCause, CallMediaRecord, CallMediaTransition, FinalizedFiles, KeptFragments,
    LocalFiles,
};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::call_port::{CallId, call_failure};
use crate::routes::closed_set_schema;

fn call_media_schema() -> RefOr<Schema> {
    closed_set_schema::<CallMedia>()
}

fn purge_kept_schema() -> RefOr<Schema> {
    closed_set_schema::<PurgeKept>()
}

fn fragments_kept_schema() -> RefOr<Schema> {
    closed_set_schema::<FragmentsKept>()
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

/// Why the desktop's last fragment release kept the call's video fragments, and when it said
/// so, by the Mac's clock.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FragmentsKeptView {
    #[schema(schema_with = fragments_kept_schema)]
    pub reason: FragmentsKept,
    pub kept_at: Timestamp,
}

/// The last fragment release report that still stands for the call's video on the Mac
/// (decision 128). The meeting page and the Settings kept list show `retrying` and `gave_up`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum KeptFragmentsView {
    /// No pass kept the fragments, the last one released them, or the report no longer stands.
    NoneKept,
    /// The last pass kept every fragment. A later pass tries again.
    Retrying(FragmentsKeptView),
    /// The last allowed pass kept every fragment. They stay until the media purge.
    GaveUp(FragmentsKeptView),
}

impl From<KeptFragments> for KeptFragmentsView {
    fn from(kept: KeptFragments) -> Self {
        match kept {
            KeptFragments::NoneKept => Self::NoneKept,
            KeptFragments::Retrying { reason, kept_at } => {
                Self::Retrying(FragmentsKeptView { reason, kept_at })
            }
            KeptFragments::GaveUp { reason, gave_up_at } => Self::GaveUp(FragmentsKeptView {
                reason,
                kept_at: gave_up_at,
            }),
        }
    }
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
    /// Decision 112: the desktop deleted the video with no Drive copy; the stems stay on the
    /// Mac, so the call can still be heard. The meeting page shows "Video deleted from this Mac;
    /// audio kept" (decision 70).
    VideoDeleted {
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
            LocalFiles::VideoDeleted { deleted_at } => Self::VideoDeleted { deleted_at },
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
    /// The Google account whose Drive holds the copy. Absent with no copy, or for a copy whose
    /// account is unknown: the desktop then asks the keeper's token, and an erase never reads a
    /// missing folder as erased.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub drive_account: Option<GoogleEmail>,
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
    pub kept_fragments: KeptFragmentsView,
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
            drive_account: record.drive_account,
            call_folder: record.call_folder,
            finalized_at,
            archived_at: record.archived_at,
            restored_at: record.restored_at,
            local_files: record.local_files.into(),
            kept_fragments: record.kept_fragments.into(),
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
