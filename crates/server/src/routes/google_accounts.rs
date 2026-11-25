//! The Google accounts for Settings: each account with each use's health, a use switched on or
//! off, the calendar match order, an account removed, and the account that keeps recordings.
//! A change that needs a scope the account's grant lacks replies `needs_sign_in` with the
//! sign-in to start, not an error.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use lifefs_core::{GoogleUse, RecordingsKeeper, UseSwitch};
use lifefs_google_accounts::uses::{UseHealth, use_of};
use lifefs_google_accounts::{
    AccountChange, AccountHealth, AccountsError, Removal, RevokeOutcome, SignInNeeded,
};
use lifefs_store::google_accounts::MatchOrderWrite;
use serde::{Deserialize, Serialize};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{IntoParams, ToSchema};

use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::closed_set_schema;
use super::google_sign_in;
use super::sources::{AuthProblemView, ConnectionStatus};
use crate::access::{ApiRoute, GoogleRoute};
use crate::api_error::{ApiError, ErrorCode, body_refused, path_refused};
use crate::app::{AppState, guarded};

/// The OAuth client, sign-in and account routes, each behind its own guard.
pub(crate) fn routes() -> OpenApiRouter<AppState> {
    let route = |route, handler| guarded(ApiRoute::Google(route), handler);
    OpenApiRouter::new()
        .merge(route(
            GoogleRoute::GetOAuthClient,
            routes!(google_sign_in::get_oauth_client),
        ))
        .merge(route(
            GoogleRoute::PutOAuthClient,
            routes!(google_sign_in::put_oauth_client),
        ))
        .merge(route(
            GoogleRoute::StartSignIn,
            routes!(google_sign_in::start_sign_in),
        ))
        .merge(route(
            GoogleRoute::SignInState,
            routes!(google_sign_in::sign_in_state),
        ))
        .merge(route(GoogleRoute::ListAccounts, routes!(list_accounts)))
        .merge(route(GoogleRoute::SetAccountUse, routes!(set_account_use)))
        .merge(route(GoogleRoute::SetMatchOrder, routes!(set_match_order)))
        .merge(route(GoogleRoute::RemoveAccount, routes!(remove_account)))
        .merge(route(
            GoogleRoute::SetRecordingsKeeper,
            routes!(set_recordings_keeper),
        ))
}

fn google_use_schema() -> RefOr<Schema> {
    closed_set_schema::<GoogleUse>()
}

fn use_switch_schema() -> RefOr<Schema> {
    closed_set_schema::<UseSwitch>()
}

/// Parses a use name, with an error that lists the valid names.
pub(crate) fn parse_use(text: &str) -> Result<GoogleUse, ApiError> {
    text.parse::<GoogleUse>()
        .map_err(|unknown| ApiError::new(ErrorCode::InvalidParams, unknown.to_string()))
}

/// The reply for a failed accounts call. The log names the kind; no reply holds an email.
pub(crate) fn accounts_failure(error: AccountsError) -> ApiError {
    tracing::warn!(error.kind = error.kind(), "google accounts call failed");
    match error {
        AccountsError::ClientNotSet => ApiError::new(
            ErrorCode::Conflict,
            "The Google OAuth client id or secret is not set.",
        ),
        AccountsError::Client(_) => ApiError::new(
            ErrorCode::Conflict,
            "The stored Google OAuth client is not valid. Store it again.",
        ),
        AccountsError::Listen => ApiError::new(
            ErrorCode::Unavailable,
            "No port on 127.0.0.1 could take Google's redirect.",
        ),
        AccountsError::Store(_) => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        AccountsError::Settings(lifefs_settings::SettingsError::Invalid { field, reason }) => {
            ApiError::new(ErrorCode::InvalidParams, format!("{field}: {reason}"))
        }
        AccountsError::Settings(lifefs_settings::SettingsError::StaleWrite) => ApiError::new(
            ErrorCode::Conflict,
            "The settings changed while saving. Try again.",
        ),
        AccountsError::Settings(_) => ApiError::new(
            ErrorCode::Internal,
            "The settings store failed. The server log has the kind.",
        ),
    }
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
    /// Every scope the account's stored grants hold.
    pub granted_scopes: Vec<String>,
}

impl From<AccountHealth> for GoogleAccountView {
    fn from(health: AccountHealth) -> Self {
        let mut granted_scopes: Vec<String> = health
            .account
            .grants
            .into_iter()
            .flat_map(|grant| grant.scopes)
            .collect();
        granted_scopes.sort_unstable();
        granted_scopes.dedup();
        Self {
            email: health.account.email,
            calendar: health.calendar.into(),
            drive_playback: health.drive_playback.into(),
            calendar_synced_at: health.calendar_synced_at,
            granted_scopes,
        }
    }
}

/// The account whose Drive keeps new recordings, or none.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "keeper", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecordingsKeeperView {
    Account { email: String },
    NoAccount,
}

impl From<RecordingsKeeper> for RecordingsKeeperView {
    fn from(keeper: RecordingsKeeper) -> Self {
        match keeper {
            RecordingsKeeper::Account(email) => Self::Account { email },
            RecordingsKeeper::NoAccount => Self::NoAccount,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GoogleAccountsView {
    /// In calendar match order: on an equal match the first names the call.
    pub accounts: Vec<GoogleAccountView>,
    pub recordings_keeper: RecordingsKeeperView,
}

/// Every Google account with each use's health, and the account that keeps recordings.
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
    let (healths, keeper) = app.google.accounts().await.map_err(accounts_failure)?;
    Ok(Json(GoogleAccountsView {
        accounts: healths.into_iter().map(GoogleAccountView::from).collect(),
        recordings_keeper: keeper.into(),
    }))
}

/// What a change did.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AccountChangeView {
    Changed,
    /// The account's grant lacks a scope the change needs, and nothing changed. Start
    /// `POST /google/sign-ins` with `login_hint` = `email` and `uses`.
    NeedsSignIn {
        email: String,
        #[schema(value_type = Vec<String>)]
        uses: Vec<GoogleUse>,
    },
}

fn change_view(change: AccountChange) -> Result<AccountChangeView, ApiError> {
    match change {
        AccountChange::Changed => Ok(AccountChangeView::Changed),
        AccountChange::NeedsSignIn(SignInNeeded { email, grant }) => {
            Ok(AccountChangeView::NeedsSignIn {
                email,
                uses: vec![use_of(grant)],
            })
        }
        AccountChange::UnknownAccount => Err(unknown_account()),
    }
}

fn unknown_account() -> ApiError {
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
    /// Google no longer knew the token.
    AlreadyInvalid,
    /// No refresh token was stored.
    NoToken,
    /// Google could not be reached. The token is deleted here; the owner can revoke it at
    /// myaccount.google.com/connections.
    Unreachable,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemovedAccountView {
    pub revoke: RevokeView,
    /// The keeper after the removal. `no_account` when the removed account kept recordings;
    /// the archive is then off.
    pub recordings_keeper: RecordingsKeeperView,
}

/// Removes an account: revokes its grant at Google, deletes its tokens, and stops its pulls.
/// Its stored observations stay.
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
    let Removal { revoke, keeper } = app
        .google
        .remove(&path.email)
        .await
        .map_err(accounts_failure)?
        .ok_or_else(unknown_account)?;
    Ok(Json(RemovedAccountView {
        revoke: match revoke {
            RevokeOutcome::Revoked => RevokeView::Revoked,
            RevokeOutcome::AlreadyInvalid => RevokeView::AlreadyInvalid,
            RevokeOutcome::NoToken => RevokeView::NoToken,
            RevokeOutcome::Unreachable => RevokeView::Unreachable,
        },
        recordings_keeper: keeper.into(),
    }))
}

/// Sets the account that keeps new recordings, or none. None turns the archive off. An account
/// needs `drive.file`.
#[utoipa::path(
    put,
    path = "/google/recordings-keeper",
    tag = "google",
    security(("bearer" = [])),
    request_body = RecordingsKeeperView,
    responses(
        (status = 200, description = "Changed, or the sign-in the account needs", body = AccountChangeView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No account has this email", body = ApiError),
        (status = 422, description = "The body is not a keeper", body = ApiError),
        (status = 503, description = "The database cannot be reached", body = ApiError),
    )
)]
pub async fn set_recordings_keeper(
    State(app): State<AppState>,
    body: Result<Json<RecordingsKeeperView>, JsonRejection>,
) -> Result<Json<AccountChangeView>, ApiError> {
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    let keeper = match input {
        RecordingsKeeperView::Account { email } => RecordingsKeeper::Account(email),
        RecordingsKeeperView::NoAccount => RecordingsKeeper::NoAccount,
    };
    let change = app
        .google
        .set_recordings_keeper(&keeper)
        .await
        .map_err(accounts_failure)?;
    change_view(change).map(Json)
}
