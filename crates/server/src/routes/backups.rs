//! `POST /backups` and `POST /backups/{backup_id}/verify`: dump the database to a file, and
//! check a dump by restoring it into a scratch database. Admin only. Both run inside the
//! request. The scratch database name is made in `lifefs-backup`; no request field reaches it.

use std::path::PathBuf;

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_backup::{BackupError, BackupRunRecord, BackupService};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// The backup service and the folder its dump files go into.
#[derive(Clone)]
pub struct ServerBackups {
    pub service: BackupService,
    pub backup_dir: PathBuf,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct BackupKey {
    /// The backup run's id, as `POST /backups` returned it.
    pub backup_id: Uuid,
}

/// One backup run. No field holds the database URL or tool output.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BackupRunView {
    pub id: Uuid,
    /// `running`, `created`, `verifying`, `verified` or `failed`.
    pub state: &'static str,
    /// The dump file on the server, once written.
    pub file_path: Option<String>,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub started_at: Timestamp,
    pub created_at: Option<Timestamp>,
    pub verified_at: Option<Timestamp>,
    /// The failed tool and its exit status.
    pub failure: Option<String>,
}

fn backup_view(run: BackupRunRecord) -> BackupRunView {
    BackupRunView {
        id: run.id,
        state: run.state.as_str(),
        file_path: run.file_path,
        bytes: run.bytes,
        sha256: run.sha256,
        started_at: run.started_at,
        created_at: run.created_at,
        verified_at: run.verified_at,
        failure: run.failure,
    }
}

fn backup_failure(error: &BackupError) -> ApiError {
    match error {
        BackupError::NotFound(_) => ApiError::new(ErrorCode::NotFound, "No backup has this id."),
        BackupError::Transition(_) | BackupError::ChangedMeanwhile(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup has no file to verify, or a verification is running.",
        ),
        BackupError::Store(lifefs_store::Error::Unreachable(_)) => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        BackupError::Store(_) | BackupError::DatabaseUrl(_) | BackupError::StoredRun { .. } => {
            ApiError::new(ErrorCode::Internal, "The backup run could not be recorded.")
        }
    }
}

/// Dumps the database with `pg_dump -Fc` into the server's backup folder. A dump that fails
/// still returns 200, with the run in `failed`.
#[utoipa::path(
    post,
    path = "/backups",
    tag = "backups",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The recorded run", body = BackupRunView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn create_backup(State(app): State<AppState>) -> Result<Json<BackupRunView>, ApiError> {
    let backups = &app.backups;
    let run = backups
        .service
        .create(&backups.backup_dir)
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok(Json(backup_view(run)))
}

/// Restores the backup into a scratch database, checks that it holds tables, and drops the
/// scratch database. A check that fails still returns 200, with the run in `failed`.
#[utoipa::path(
    post,
    path = "/backups/{backup_id}/verify",
    tag = "backups",
    security(("bearer" = [])),
    params(BackupKey),
    responses(
        (status = 200, description = "The run after the verification", body = BackupRunView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no admin scope", body = ApiError),
        (status = 404, description = "No backup has this id", body = ApiError),
        (status = 409, description = "No file to verify, or a verification is running", body = ApiError),
        (status = 422, description = "The id is not a UUID", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn verify_backup(
    State(app): State<AppState>,
    path: Result<Path<BackupKey>, PathRejection>,
) -> Result<Json<BackupRunView>, ApiError> {
    let Path(BackupKey { backup_id }) = path.map_err(|_| {
        ApiError::new(ErrorCode::InvalidParams, "backup_id must be a UUID.")
    })?;
    let run = app
        .backups
        .service
        .verify(backup_id)
        .await
        .map_err(|error| backup_failure(&error))?;
    Ok(Json(backup_view(run)))
}
