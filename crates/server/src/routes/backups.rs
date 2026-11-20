//! `POST /backups`, `POST /backups/{backup_id}/verify`, `GET /backups` and
//! `GET /backups/{backup_id}`. Admin only. The two writes return 202 once the run is recorded;
//! the dump or the restore goes on in a task `lifefs-backup` owns, so a dropped request does not
//! stop it. Poll `GET /backups/{backup_id}` for the end state. No request field reaches a
//! database name or a file path.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_backup::{BackupError, BackupRunRecord, BackupService};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// The backup service, with its folder and tools fixed at server start.
#[derive(Clone)]
pub struct ServerBackups {
    pub service: BackupService,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct BackupKey {
    /// The backup run's id, as `POST /backups` returned it.
    pub backup_id: Uuid,
}

/// The state names of a backup run.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupRunStateView {
    Running,
    Created,
    Verifying,
    Verified,
    /// The verification failed. `POST /backups/{backup_id}/verify` may run it again.
    VerifyFailed,
    /// The dump failed and left no file. Final.
    DumpFailed,
    /// Retention deleted the file. Final.
    Pruned,
}

/// One backup run. No field holds the database URL. Which optional fields hold a value
/// depends on `state`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BackupRunView {
    pub id: Uuid,
    pub state: BackupRunStateView,
    /// The dump file on the server: planned while `running`, deleted once `pruned`.
    pub file_path: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub started_at: Timestamp,
    pub created_at: Option<Timestamp>,
    pub verified_at: Option<Timestamp>,
    pub pruned_at: Option<Timestamp>,
    /// Why the dump or the verification failed, with the tool's exit and the tail of its
    /// stderr. Can quote stored rows.
    pub failure: Option<String>,
}

/// Up to 50 runs, newest first.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BackupRunList {
    pub runs: Vec<BackupRunView>,
}

const fn state_view(state: lifefs_backup::BackupRunState) -> BackupRunStateView {
    use lifefs_backup::BackupRunState as State;
    match state {
        State::Running => BackupRunStateView::Running,
        State::Created => BackupRunStateView::Created,
        State::Verifying => BackupRunStateView::Verifying,
        State::Verified => BackupRunStateView::Verified,
        State::VerifyFailed => BackupRunStateView::VerifyFailed,
        State::DumpFailed => BackupRunStateView::DumpFailed,
        State::Pruned => BackupRunStateView::Pruned,
    }
}

fn backup_view(record: &BackupRunRecord) -> BackupRunView {
    let run = &record.run;
    let dump = run.dump();
    BackupRunView {
        id: record.id,
        state: state_view(run.state()),
        file_path: run.path().map(|path| path.as_str().to_owned()),
        bytes: dump.map(|dump| dump.bytes),
        sha256: dump.map(|dump| dump.sha256.as_str().to_owned()),
        started_at: record.started_at,
        created_at: run.created_at(),
        verified_at: run.verified_at(),
        pruned_at: run.pruned_at(),
        failure: run.failure().map(str::to_owned),
    }
}

fn backup_failure(error: &BackupError) -> ApiError {
    match error {
        BackupError::NotFound(_) => ApiError::new(ErrorCode::NotFound, "No backup has this id."),
        BackupError::Busy => ApiError::new(
            ErrorCode::Conflict,
            "Another backup or verification is running. Try again when it ends.",
        ),
        BackupError::Transition(_) | BackupError::ChangedMeanwhile(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup has no file to verify in its current state.",
        ),
        BackupError::OutsideFolder(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup file is not in the server's backup folder.",
        ),
        BackupError::ToolMissing(missing) => ApiError::new(
            ErrorCode::Unavailable,
            format!("{} was not found on the server.", missing.tool),
        ),
        BackupError::Store(lifefs_store::Error::Unreachable(_)) => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        BackupError::Store(_)
        | BackupError::DatabaseUrl(_)
        | BackupError::Folder(_)
        | BackupError::StoredRun(_)
        | BackupError::PasswordFile(_)
        | BackupError::TaskEnded => {
            ApiError::new(ErrorCode::Internal, "The backup run could not be recorded.")
        }
    }
}

fn backup_key(path: Result<Path<BackupKey>, PathRejection>) -> Result<Uuid, ApiError> {
    let Path(BackupKey { backup_id }) =
        path.map_err(|_| ApiError::new(ErrorCode::InvalidParams, "backup_id must be a UUID."))?;
    Ok(backup_id)
}

/// Starts `pg_dump -Fc` into the server's backup folder and returns the run in `running`.
#[utoipa::path(
    post,
    path = "/backups",
    tag = "backups",
    security(("bearer" = [])),
    responses(
        (status = 202, description = "The run, recorded and started", body = BackupRunView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 409, description = "Another backup operation is running", body = ApiError),
        (status = 503, description = "The database or a Postgres tool is not available", body = ApiError),
    )
)]
pub async fn create_backup(
    State(app): State<AppState>,
) -> Result<(StatusCode, Json<BackupRunView>), ApiError> {
    let operation = app
        .backups
        .service
        .create()
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok((StatusCode::ACCEPTED, Json(backup_view(&operation.started))))
}

/// Starts a restore of the run's file into a scratch database and returns the run in
/// `verifying`. The check compares the restored schema with the live one.
#[utoipa::path(
    post,
    path = "/backups/{backup_id}/verify",
    tag = "backups",
    security(("bearer" = [])),
    params(BackupKey),
    responses(
        (status = 202, description = "The run, moved to verifying", body = BackupRunView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "No backup has this id", body = ApiError),
        (status = 409, description = "No file to verify, or another backup operation is running", body = ApiError),
        (status = 422, description = "The id is not a UUID", body = ApiError),
        (status = 503, description = "The database or a Postgres tool is not available", body = ApiError),
    )
)]
pub async fn verify_backup(
    State(app): State<AppState>,
    path: Result<Path<BackupKey>, PathRejection>,
) -> Result<(StatusCode, Json<BackupRunView>), ApiError> {
    let backup_id = backup_key(path)?;
    let operation = app
        .backups
        .service
        .verify(backup_id)
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok((StatusCode::ACCEPTED, Json(backup_view(&operation.started))))
}

/// The newest backup runs, newest first, at most 50.
#[utoipa::path(
    get,
    path = "/backups",
    tag = "backups",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The newest runs", body = BackupRunList),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn list_backups(State(app): State<AppState>) -> Result<Json<BackupRunList>, ApiError> {
    let records = app
        .backups
        .service
        .recent()
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok(Json(BackupRunList {
        runs: records.iter().map(backup_view).collect(),
    }))
}

/// One backup run as it now stands.
#[utoipa::path(
    get,
    path = "/backups/{backup_id}",
    tag = "backups",
    security(("bearer" = [])),
    params(BackupKey),
    responses(
        (status = 200, description = "The run", body = BackupRunView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "No backup has this id", body = ApiError),
        (status = 422, description = "The id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn get_backup(
    State(app): State<AppState>,
    path: Result<Path<BackupKey>, PathRejection>,
) -> Result<Json<BackupRunView>, ApiError> {
    let backup_id = backup_key(path)?;
    let record = app
        .backups
        .service
        .run(backup_id)
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok(Json(backup_view(&record)))
}
