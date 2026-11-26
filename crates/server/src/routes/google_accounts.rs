//! The Google accounts for Settings: each account with each use's health and the Drive copy, a
//! use switched on or off, the calendar match order, and an account removed. The Drive copy's
//! own write is in `google_drive_copy.rs`.
//! A change that needs a scope the account's grant lacks replies `needs_sign_in` with the
//! sign-in to start, not an error.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::{GoogleEmail, GoogleUse, UseSwitch};
use lifefs_google_accounts::uses::{UseHealth, use_of};
use lifefs_google_accounts::{
    AccountChange, AccountHealth, DriveCopyHealth, Removal, RevokeOutcome, SignInAsk, SignInNeeded,
};
use lifefs_store::google_accounts::MatchOrderWrite;
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::ArrayBuilder;
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};

use super::closed_set_schema;
use super::google_drive_copy::DriveCopyChoice;
use super::google_routes::{accounts_failure, parse_use};
use super::sources::{AuthProblemView, ConnectionStatus};
use crate::api_error::{ApiError, ErrorCode, body_refused, path_refused};
use crate::app::AppState;

fn google_use_schema() -> RefOr<Schema> {
    closed_set_schema::<GoogleUse>()
}

/// A list of Google uses, each one of the closed set.
pub(super) fn google_uses_schema() -> RefOr<Schema> {
    ArrayBuilder::new()
        .items(closed_set_schema::<GoogleUse>())
        .build()
        .into()
}

fn use_switch_schema() -> RefOr<Schema> {
    closed_set_schema::<UseSwitch>()
}

/// One use's health on one account.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "health", rename_all = "snake_case")]
pub enum UseHealthView {
    Off,
    /// On, but the stored grant cannot serve it: the account signs in again.
    NeedsSignIn {
        problem: AuthProblemView,
    },
    /// On, with the scopes held; no request has used the grant yet.
    NotChecked,
    /// On: the state the last request left. Calendar: the source connection. Drive playback:
    /// the account's Drive connection.
    Connection {
        status: ConnectionStatus,
    },
}

impl From<UseHealth> for UseHealthView {
    fn from(health: UseHealth) -> Self {
        match health {
            UseHealth::Off => Self::Off,
            UseHealth::NeedsSignIn(problem) => Self::NeedsSignIn {
                problem: problem.into(),
            },
            UseHealth::NotChecked => Self::NotChecked,
            UseHealth::Connection(connection) => Self::Connection {
                status: connection.into(),
            },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GoogleAccountView {
    pub email: String,
    pub calendar: UseHealthView,
    pub drive_playback: UseHealthView,
    /// When a calendar pull for the account last finished. Absent before the first one.
    pub calendar_synced_at: Option<Timestamp>,
    /// Whether the account can be chosen for the Drive copy: a grant allows writing to its Drive.
    pub can_keep_recordings: bool,
    /// Whether meeting-capture shares the account's grant under the stored OAuth client: removing
    /// the account revokes it, which ends meeting-capture's access too.
    pub shares_grant_with_meeting_capture: bool,
}

impl From<AccountHealth> for GoogleAccountView {
    fn from(health: AccountHealth) -> Self {
        Self {
            email: health.account.email.as_str().to_owned(),
            calendar: health.calendar.into(),
            drive_playback: health.drive_playback.into(),
            calendar_synced_at: health.calendar_synced_at,
            can_keep_recordings: health.can_keep_recordings,
            shares_grant_with_meeting_capture: health.shares_grant_with_meeting_capture,
        }
    }
}

/// The Drive copy of call media, with the keeper's Drive health.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "copy", rename_all = "snake_case")]
pub enum DriveCopyView {
    Off,
    /// New recordings go to `keeper`'s Drive.
    On {
        keeper: String,
        /// The keeper's `drive.file` grant and Drive connection: never `off`.
        drive: UseHealthView,
    },
}

impl From<DriveCopyHealth> for DriveCopyView {
    fn from(copy: DriveCopyHealth) -> Self {
        match copy {
            DriveCopyHealth::Off => Self::Off,
            DriveCopyHealth::On { keeper, health } => Self::On {
                keeper: keeper.as_str().to_owned(),
                drive: health.into(),
            },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GoogleAccountsView {
    /// In calendar match order: on an equal match the first names the call.
    pub accounts: Vec<GoogleAccountView>,
    pub drive_copy: DriveCopyView,
}

/// Every Google account with each use's health, and the Drive copy.
#[utoipa::path(
    get,
    path = "/google/accounts",
    tag = "google",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The accounts in match order", body = GoogleAccountsView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn list_accounts(
    State(app): State<AppState>,
) -> Result<Json<GoogleAccountsView>, ApiError> {
    let (healths, drive_copy) = app.google.accounts().await.map_err(accounts_failure)?;
    Ok(Json(GoogleAccountsView {
        accounts: healths.into_iter().map(GoogleAccountView::from).collect(),
        drive_copy: drive_copy.into(),
    }))
}

/// What a change did.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AccountChangeView {
    Changed,
    /// The account's grant lacks a scope the change needs, and nothing changed. Start
    /// `POST /google/sign-ins` with `login_hint` = `email`, `uses` and `scopes_only` as given.
    NeedsSignIn {
        email: String,
        /// The uses to sign in for and switch on.
        #[schema(schema_with = google_uses_schema)]
        uses: Vec<GoogleUse>,
        /// The uses whose scopes the sign-in asks without switching them on.
        #[schema(schema_with = google_uses_schema)]
        scopes_only: Vec<GoogleUse>,
    },
}

pub(super) fn change_view(change: AccountChange) -> Result<AccountChangeView, ApiError> {
    match change {
        AccountChange::Changed => Ok(AccountChangeView::Changed),
        AccountChange::NeedsSignIn(SignInNeeded { email, ask }) => {
            let (uses, scopes_only) = match ask {
                SignInAsk::TurnOn(google_use) => (vec![google_use], Vec::new()),
                SignInAsk::ScopesOnly(grant) => (Vec::new(), vec![use_of(grant)]),
            };
            Ok(AccountChangeView::NeedsSignIn {
                email: email.as_str().to_owned(),
                uses,
                scopes_only,
            })
        }
        AccountChange::UnknownAccount => Err(unknown_account()),
    }
}

pub(super) fn unknown_account() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "No Google account has this email.")
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AccountPath {
    pub email: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct AccountUsePath {
    pub email: String,
    #[param(schema_with = google_use_schema, required = true)]
    pub google_use: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UseSwitchInput {
    #[schema(schema_with = use_switch_schema)]
    pub switch: String,
}

/// Switches one use of one account on or off. Calendar off pauses the account's pulls and
/// drops it from the match; Calendar on resumes them.
#[utoipa::path(
    put,
    path = "/google/accounts/{email}/uses/{google_use}",
    tag = "google",
    security(("bearer" = [])),
    params(AccountUsePath),
    request_body = UseSwitchInput,
    responses(
        (status = 200, description = "Changed, or the sign-in the change needs", body = AccountChangeView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No account has this email", body = ApiError),
        (status = 422, description = "An unknown use or switch", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn set_account_use(
    State(app): State<AppState>,
    path: Result<Path<AccountUsePath>, PathRejection>,
    body: Result<Json<UseSwitchInput>, JsonRejection>,
) -> Result<Json<AccountChangeView>, ApiError> {
    let Path(path) = path.map_err(|rejection| path_refused(&rejection))?;
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    let google_use = parse_use(&path.google_use)?;
    let switch = input
        .switch
        .parse::<UseSwitch>()
        .map_err(|unknown| ApiError::new(ErrorCode::InvalidParams, unknown.to_string()))?;
    let change = app
        .google
        .set_use(&path.email, google_use, switch)
        .await
        .map_err(accounts_failure)?;
    if google_use == GoogleUse::DrivePlayback
        && switch == UseSwitch::Off
        && let Ok(email) = GoogleEmail::parse(&path.email)
    {
        app.drive_stream.forget_account(&email);
    }
    change_view(change).map(Json)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchOrderInput {
    /// Every account's email, once each, first match first.
    pub emails: Vec<String>,
}

/// Sets the calendar match order.
#[utoipa::path(
    put,
    path = "/google/accounts/match-order",
    tag = "google",
    security(("bearer" = [])),
    request_body = MatchOrderInput,
    responses(
        (status = 204, description = "Stored"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 422, description = "The list is not every account once", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn set_match_order(
    State(app): State<AppState>,
    body: Result<Json<MatchOrderInput>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    let written = app
        .google
        .set_match_order(&input.emails)
        .await
        .map_err(accounts_failure)?;
    match written {
        MatchOrderWrite::Written => Ok(StatusCode::NO_CONTENT),
        MatchOrderWrite::NotEveryAccount => Err(ApiError::new(
            ErrorCode::InvalidParams,
            "emails must name every Google account exactly once.",
        )),
    }
}

/// How the revoke at Google went.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RevokeView {
    Revoked,
    /// Google no longer knew any token.
    AlreadyInvalid,
    /// No grant was revoked: no token was stored, or each grant was left at Google.
    NoToken,
    /// A token did not open with the server's key file, so nothing asked Google. The token is
    /// deleted here; the owner can revoke it at myaccount.google.com/connections.
    Unreadable,
    /// Google could not be reached, or refused, and no other token's revoke ended the grant.
    /// The token is deleted here; the owner can revoke it at myaccount.google.com/connections.
    GoogleFailed,
}

impl From<RevokeOutcome> for RevokeView {
    fn from(outcome: RevokeOutcome) -> Self {
        match outcome {
            RevokeOutcome::Revoked => Self::Revoked,
            RevokeOutcome::AlreadyInvalid => Self::AlreadyInvalid,
            RevokeOutcome::NoToken => Self::NoToken,
            RevokeOutcome::Unreadable => Self::Unreadable,
            RevokeOutcome::GoogleFailed => Self::GoogleFailed,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemovedAccountView {
    pub revoke: RevokeView,
    /// The Drive copy after the removal: `off` when the removed account was the keeper.
    pub drive_copy: DriveCopyChoice,
}

/// Removes an account: deletes its tokens, stops its pulls, turns the Drive copy off when it was
/// the keeper, then revokes its grant at Google. Its stored observations stay.
#[utoipa::path(
    delete,
    path = "/google/accounts/{email}",
    tag = "google",
    security(("bearer" = [])),
    params(AccountPath),
    responses(
        (status = 200, description = "Removed", body = RemovedAccountView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No account has this email", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn remove_account(
    State(app): State<AppState>,
    path: Result<Path<AccountPath>, PathRejection>,
) -> Result<Json<RemovedAccountView>, ApiError> {
    let Path(path) = path.map_err(|rejection| path_refused(&rejection))?;
    let Removal {
        email,
        revoke,
        drive_copy,
    } = app
        .google
        .remove(&path.email)
        .await
        .map_err(accounts_failure)?
        .ok_or_else(unknown_account)?;
    app.drive_stream.forget_account(&email);
    Ok(Json(RemovedAccountView {
        revoke: revoke.into(),
        drive_copy: drive_copy.into(),
    }))
}
