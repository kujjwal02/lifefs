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
use lifefs_backup::{
    BackupError, BackupRun, BackupRunId, BackupRunRecord, BackupService, DumpFile,
};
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

/// A finished dump file on the server.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DumpFileView {
    pub file_path: String,
    pub bytes: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// One backup run, by state. No field holds the database URL.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackupRunView {
    /// `pg_dump` writes the partial file beside `file_path`.
    Running {
        id: Uuid,
        started_at: Timestamp,
        file_path: String,
    },
    Created {
        id: Uuid,
        started_at: Timestamp,
        dump: DumpFileView,
        created_at: Timestamp,
    },
    Verifying {
        id: Uuid,
        started_at: Timestamp,
        dump: DumpFileView,
        created_at: Timestamp,
    },
    Verified {
        id: Uuid,
        started_at: Timestamp,
        dump: DumpFileView,
        created_at: Timestamp,
        verified_at: Timestamp,
    },
    /// The verification failed. `POST /backups/{backup_id}/verify` may run it again.
    VerifyFailed {
        id: Uuid,
        started_at: Timestamp,
        dump: DumpFileView,
        created_at: Timestamp,
        /// The tool's exit and the tail of its stderr. Can quote stored rows.
        failure: String,
    },
    /// The dump failed and left no file. Final.
    DumpFailed {
        id: Uuid,
        started_at: Timestamp,
        /// The tool's exit and the tail of its stderr. Can quote stored rows.
        failure: String,
    },
    /// Retention deleted the file. Final.
    Pruned {
        id: Uuid,
        started_at: Timestamp,
        dump: DumpFileView,
        created_at: Timestamp,
        pruned_at: Timestamp,
    },
}

/// Up to 50 runs, newest first.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BackupRunList {
    pub runs: Vec<BackupRunView>,
}

fn dump_view(dump: &DumpFile) -> DumpFileView {
    DumpFileView {
        file_path: dump.path.as_str().to_owned(),
        bytes: dump.bytes,
        sha256: dump.sha256.as_str().to_owned(),
    }
}

fn backup_view(record: &BackupRunRecord) -> BackupRunView {
    let id = record.id.as_uuid();
    let started_at = record.started_at;
    match &record.run {
        BackupRun::Running { path } => BackupRunView::Running {
            id,
            started_at,
            file_path: path.as_str().to_owned(),
        },
        BackupRun::Created { dump, created_at } => BackupRunView::Created {
            id,
            started_at,
            dump: dump_view(dump),
            created_at: *created_at,
        },
        BackupRun::Verifying { dump, created_at } => BackupRunView::Verifying {
            id,
            started_at,
            dump: dump_view(dump),
            created_at: *created_at,
        },
        BackupRun::Verified {
            dump,
            created_at,
            verified_at,
        } => BackupRunView::Verified {
            id,
            started_at,
            dump: dump_view(dump),
            created_at: *created_at,
            verified_at: *verified_at,
        },
        BackupRun::VerifyFailed {
            dump,
            created_at,
            failure,
        } => BackupRunView::VerifyFailed {
            id,
            started_at,
            dump: dump_view(dump),
            created_at: *created_at,
            failure: failure.clone(),
        },
        BackupRun::DumpFailed { failure } => BackupRunView::DumpFailed {
            id,
            started_at,
            failure: failure.clone(),
        },
        BackupRun::Pruned {
            dump,
            created_at,
            pruned_at,
        } => BackupRunView::Pruned {
            id,
            started_at,
            dump: dump_view(dump),
            created_at: *created_at,
            pruned_at: *pruned_at,
        },
    }
}

fn backup_failure(error: &BackupError) -> ApiError {
    let failure = match error {
        BackupError::NotFound(_) => ApiError::new(ErrorCode::NotFound, "No backup has this id."),
        BackupError::Busy => ApiError::new(
            ErrorCode::Conflict,
            "Another backup or verification is running. Try again when it ends.",
        ),
        BackupError::Transition(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup has no file to verify in its current state.",
        ),
        BackupError::ChangedMeanwhile(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup run changed state during the request. Read it and try again.",
        ),
        BackupError::OutsideFolder(_) => ApiError::new(
            ErrorCode::Conflict,
            "The backup file is not in the server's backup folder.",
        ),
        BackupError::ToolMissing(missing) => ApiError::new(
            ErrorCode::Unavailable,
            format!(
                "{} was not found on the server. Install the Postgres client tools and restart the server.",
                missing.tool
            ),
        ),
        BackupError::Folder(folder) => ApiError::new(
            ErrorCode::Unavailable,
            format!("The backup folder cannot be used: {folder}. Fix it and restart the server."),
        ),
        BackupError::Store(lifefs_store::Error::Unreachable(_)) => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        BackupError::Store(_)
        | BackupError::DatabaseUrl(_)
        | BackupError::StoredRun(_)
        | BackupError::PasswordFile(_)
        | BackupError::TaskEnded => {
            ApiError::new(ErrorCode::Internal, "The backup run could not be recorded.")
        }
    };
    if failure.code.status().is_server_error() {
        tracing::warn!(error.kind = error.kind(), "a backup request failed");
    }
    failure
}

fn backup_key(path: Result<Path<BackupKey>, PathRejection>) -> Result<BackupRunId, ApiError> {
    let Path(BackupKey { backup_id }) =
        path.map_err(|_| ApiError::new(ErrorCode::InvalidParams, "backup_id must be a UUID."))?;
    Ok(BackupRunId::from_uuid(backup_id))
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
        (status = 500, description = "The run could not be recorded", body = ApiError),
        (status = 503, description = "The database, the backup folder or a Postgres tool is not available", body = ApiError),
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
        (status = 500, description = "The run could not be recorded", body = ApiError),
        (status = 503, description = "The database, the backup folder or a Postgres tool is not available", body = ApiError),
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
        (status = 500, description = "The run could not be recorded or read", body = ApiError),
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
        (status = 500, description = "The run could not be recorded or read", body = ApiError),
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
