//! `POST /media/purge-due`: marks the records whose retention has passed, and lists the records
//! the desktop may delete files for and the copies it must erase (decision 87).
//! `GET /media/purge-kept`: the records whose files the desktop kept, for the Settings list
//! (decision 79), and those whose video fragments a release kept (decision 128).

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use lifefs_core::CallMedia;
use lifefs_settings::MediaRetention;
use serde::Deserialize;
use utoipa::ToSchema;

use super::CallMediaRecord;
use super::erase_list::{EraseOrder, PurgeDueReply, purge_enabled};
use super::routes::CallMediaView;
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;
use crate::call_port::{CallStoreError, call_failure};

/// `POST /media/purge-due` body: the desktop's retention setting and its video purge switch.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PurgeDueRequest {
    /// The desktop's `media_retention_days`, from 1 to 3650 (decision 84).
    #[schema(value_type = u32, minimum = 1, maximum = 3650)]
    pub retention_days: MediaRetention,
    /// The desktop's `media_video_purge_without_drive_copy` (decision 112). Absent reads as off.
    #[serde(default)]
    pub video_purge_without_drive_copy: bool,
}

/// Marks every `archived` record whose capture ended, and whose last restore happened,
/// `retention_days` ago or longer as due for purge, then lists the records due whose delete the
/// desktop has not reported, and the copies the desktop must erase. Marks nothing and lists no
/// record while `media.purge_enabled` or the Drive copy is off, also for a record marked before
/// then: off means no file is deleted for the retention. With `video_purge_without_drive_copy`
/// on, it also marks every `finalized` record with video whose retention has passed as due for a
/// video purge (decision 112) and lists those records; with it off, it moves such marks back to
/// `finalized`. A repeat with the same body marks nothing new. It is a POST because the mark
/// moves records.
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
    let mut records = if purge_enabled(&app).await? {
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
    records.extend(video_purge_records(&app, &request).await?);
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
/// of refused purges (decision 79). Retry runs the desktop's purge pass again. Purge records
/// are absent while `media.purge_enabled` or the Drive copy is off. The list also holds the
/// calls whose video fragments a release kept, while that report stands (decision 128).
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
    let is_purge_enabled = purge_enabled(&app).await?;
    Ok(Json(
        super::kept_list::titled_kept(&app, is_purge_enabled).await?,
    ))
}

/// Decision 112: marks the video purges the switch allows and lists the records due for one,
/// or, with the switch off, withdraws every such mark and lists none. Needs no Drive copy and no
/// `media.purge_enabled`: the switch is the owner's consent to lose the video.
async fn video_purge_records(
    app: &AppState,
    request: &PurgeDueRequest,
) -> Result<Vec<CallMediaRecord>, ApiError> {
    if !request.video_purge_without_drive_copy {
        let withdrawn = app
            .media
            .withdraw_video_purge()
            .await
            .map_err(call_failure)?;
        if !withdrawn.marked.is_empty() {
            log_moved_to(withdrawn.marked.len(), CallMedia::VideoPurgeWithdrawn);
        }
        return Ok(Vec::new());
    }
    let sweep = app
        .media
        .mark_video_purge_due(request.retention_days)
        .await
        .map_err(call_failure)?;
    if !sweep.marked.is_empty() {
        log_moved_to(sweep.marked.len(), CallMedia::VideoPurgeDue);
    }
    app.media.video_purge_due().await.map_err(call_failure)
}

fn log_voice_erases_unread(failure: CallStoreError) {
    tracing::warn!(
        error.kind = failure.kind(),
        "the redacted voices could not be read; the purge-due reply leaves them out this time"
    );
}

fn log_marked(count: usize) {
    log_moved_to(count, CallMedia::PurgeDue);
}

fn log_moved_to(count: usize, state: CallMedia) {
    tracing::info!(
        call.count = count,
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(state),
        "call media marked or unmarked for purge"
    );
}
