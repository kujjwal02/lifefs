//! `PUT /google/drive-copy`: turns the Drive copy of call media off, or on to one account, the
//! keeper. One closed value, so the copy is never on without a keeper. The keeper needs
//! `drive.file`; without it the reply names the sign-in that asks it, which switches no use on.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use lifefs_core::{DriveCopy, GoogleEmail};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::google_accounts::{AccountChangeView, change_view};
use super::google_routes::accounts_failure;
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;

/// The Drive copy: off, or on to `keeper`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "copy", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriveCopyChoice {
    Off,
    /// New recordings go to `keeper`'s Drive. Copies made before stay where they are.
    On {
        keeper: String,
    },
}

impl From<DriveCopy> for DriveCopyChoice {
    fn from(copy: DriveCopy) -> Self {
        match copy {
            DriveCopy::Off => Self::Off,
            DriveCopy::On { keeper } => Self::On {
                keeper: keeper.as_str().to_owned(),
            },
        }
    }
}

/// Turns the Drive copy off, or on to one account. On needs the account's `drive.file`.
#[utoipa::path(
    put,
    path = "/google/drive-copy",
    tag = "google",
    security(("bearer" = [])),
    request_body = DriveCopyChoice,
    responses(
        (status = 200, description = "Changed, or the sign-in the keeper needs", body = AccountChangeView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No account has this email", body = ApiError),
        (status = 422, description = "The body is no Drive copy, or the keeper is no email", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn set_drive_copy(
    State(app): State<AppState>,
    body: Result<Json<DriveCopyChoice>, JsonRejection>,
) -> Result<Json<AccountChangeView>, ApiError> {
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    let copy = match input {
        DriveCopyChoice::Off => DriveCopy::Off,
        DriveCopyChoice::On { keeper } => DriveCopy::On {
            keeper: GoogleEmail::parse(&keeper)
                .map_err(|error| ApiError::new(ErrorCode::InvalidParams, error.to_string()))?,
        },
    };
    let change = app
        .google
        .set_drive_copy(&copy)
        .await
        .map_err(accounts_failure)?;
    change_view(change).map(Json)
}
