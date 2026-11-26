//! `POST /google/drive/token`: a short-lived Google access token for the `drive.file` scope of
//! one account, so the desktop's archive, erase and restore steps reach Drive while the refresh
//! token and the OAuth client secret stay on the server. A new copy goes to the keeper; a run
//! keeps the account it started with; a stored copy is read in the account that holds it. The
//! token is never stored or logged: it passes through memory only, and a failure reply never
//! carries Google's error text. Each answer moves that account's Drive connection (decision 77),
//! which `GET /google/accounts` shows for Settings.

use std::num::NonZeroU32;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse as _, Response};
use governor::{DefaultDirectRateLimiter, Quota};
use jiff::Timestamp;
use lifefs_core::{
    AuthProblem, DriveCopy, GoogleEmail, PullFault, SourceConnection, SourceConnectionEvent,
};
use lifefs_google_accounts::{GoogleAccounts, GrantLookup};
use lifefs_settings::SecretValue;
use lifefs_source_google_calendar::scopes::DRIVE_FILE;
use lifefs_source_google_calendar::{NarrowedAccessToken, OAuthClient};
use lifefs_source_sdk::SourceError;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::google_routes::accounts_failure;
use crate::api_error::{ApiError, ErrorCode, body_refused};
use crate::app::AppState;

/// Token requests per minute, all callers together. An archive run asks once per call, and a
/// token lasts an hour, so this is far above real use. It stops a leaked device token from
/// turning the route into a loop against Google's token endpoint.
const TOKENS_PER_MINUTE: NonZeroU32 = NonZeroU32::MIN.saturating_add(5);

/// The shared rate limit of the route.
pub struct DriveTokenLimit(DefaultDirectRateLimiter);

impl Default for DriveTokenLimit {
    fn default() -> Self {
        Self(DefaultDirectRateLimiter::direct(Quota::per_minute(
            TOKENS_PER_MINUTE,
        )))
    }
}

/// What the token is for, which names the account whose Drive it opens.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(tag = "purpose", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriveTokenPurpose {
    /// The first token of an archive run: the keeper's, while the Drive copy is on.
    NewUpload,
    /// A renewal in an archive run that started with `account`'s token. Refused once `account`
    /// is no longer the keeper, so one run never spans two Drives.
    ContinueUpload { account: String },
    /// An erase, restore or verify of a copy that `account`'s Drive holds, whether or not the
    /// Drive copy is on now.
    StoredFiles { account: String },
}

/// What the desktop's Drive step may do now. No `Debug`: one variant holds a token.
#[derive(Serialize, ToSchema)]
#[serde(tag = "grant", rename_all = "snake_case")]
pub enum DriveTokenReply {
    Granted {
        /// Opens `drive.file` only. Never stored; sent to Google's Drive API as a bearer token.
        access_token: String,
        /// The account whose Drive the token opens. An archive run records it with the copy.
        account: String,
        /// Seconds until Google refuses the token. Absent when Google did not say.
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_in_s: Option<u64>,
        /// The setting `drive.root_folder`: the top folder in My Drive for the uploads.
        root_folder: String,
    },
    /// A new copy or a renewal while the Drive copy is off. No secret was read.
    CopyOff,
    /// A renewal for an account that is no longer the keeper. The run starts again from the top
    /// with a new copy token. No secret was read.
    KeeperChanged,
    /// The owner must sign in to Google with Drive access before a call can be archived.
    NeedsConsent { reason: DriveConsentProblem },
}

/// Why the stored Google grant cannot give a Drive token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveConsentProblem {
    /// No account has the address, or no refresh token is stored for it.
    NotSignedIn,
    /// The stored grant does not include `drive.file`.
    MissingScope,
    /// Google refused the refresh token: revoked or expired.
    Revoked,
    /// Google refused the OAuth client.
    ClientRefused,
}

impl From<AuthProblem> for DriveConsentProblem {
    fn from(problem: AuthProblem) -> Self {
        match problem {
            AuthProblem::NotSignedIn => Self::NotSignedIn,
            AuthProblem::MissingScope => Self::MissingScope,
            AuthProblem::Revoked => Self::Revoked,
            AuthProblem::ClientRefused => Self::ClientRefused,
        }
    }
}

/// A short-lived Drive access token for the desktop's Drive steps. Device tokens open it.
#[utoipa::path(
    post,
    path = "/google/drive/token",
    tag = "google",
    security(("bearer" = [])),
    request_body = DriveTokenPurpose,
    responses(
        (status = 200, description = "A token, or why there is none: the copy is off, the keeper changed, or the account must sign in with Drive access", body = DriveTokenReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 409, description = "The Google OAuth client id or secret is not set", body = ApiError),
        (status = 422, description = "The body names no purpose, or an account that is no email", body = ApiError),
        (status = 429, description = "Too many token requests in the last minute", body = ApiError),
        (status = 503, description = "Google's token endpoint cannot be reached", body = ApiError),
    )
)]
pub async fn drive_token(
    State(app): State<AppState>,
    body: Result<Json<DriveTokenPurpose>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(purpose) = body.map_err(|rejection| body_refused(&rejection))?;
    if app.drive_tokens.0.check().is_err() {
        return Err(ApiError::new(
            ErrorCode::Busy,
            "Too many Drive token requests. Try again in a minute.",
        ));
    }
    let accounts = app.google.as_ref();
    let account = match token_account(accounts, purpose).await? {
        Ok(account) => account,
        Err(refused) => return Ok(not_stored(refused)),
    };
    let settings =
        app.settings.settings().await.map_err(|_error| {
            ApiError::new(ErrorCode::Internal, "The settings could not be read.")
        })?;
    let lookup = accounts
        .refresh_token_for(account.as_str(), DRIVE_FILE)
        .await
        .map_err(accounts_failure)?;
    let refresh_token = match lookup {
        GrantLookup::Token(refresh_token) => refresh_token,
        GrantLookup::Missing(problem) => {
            record(accounts, account.as_str(), auth_lost(problem)).await;
            return Ok(not_stored(DriveTokenReply::NeedsConsent {
                reason: problem.into(),
            }));
        }
    };
    let client = accounts.oauth_client().await.map_err(accounts_failure)?;
    let narrowed = recorded_token(
        accounts,
        account.as_str(),
        &client,
        &refresh_token,
        DRIVE_FILE,
    );
    let reply = match narrowed.await {
        Ok(token) => DriveTokenReply::Granted {
            access_token: token.access_token.secret().clone(),
            account: account.as_str().to_owned(),
            expires_in_s: token.expires_in.map(|lifetime| lifetime.as_secs()),
            root_folder: settings.drive.root_folder,
        },
        Err(TokenRefusal::NeedsAuth(problem)) => DriveTokenReply::NeedsConsent {
            reason: problem.into(),
        },
        Err(TokenRefusal::Unreachable) => return Err(unreachable_google()),
    };
    Ok(not_stored(reply))
}

/// The account whose Drive `purpose` opens, or the reply that refuses it before any secret is
/// read.
async fn token_account(
    accounts: &GoogleAccounts,
    purpose: DriveTokenPurpose,
) -> Result<Result<GoogleEmail, DriveTokenReply>, ApiError> {
    let parse = |account: &str| {
        GoogleEmail::parse(account)
            .map_err(|error| ApiError::new(ErrorCode::InvalidParams, error.to_string()))
    };
    let copy = || async { accounts.drive_copy().await.map_err(accounts_failure) };
    Ok(match purpose {
        DriveTokenPurpose::StoredFiles { account } => Ok(parse(&account)?),
        DriveTokenPurpose::NewUpload => match copy().await? {
            DriveCopy::On { keeper } => Ok(keeper),
            DriveCopy::Off => Err(DriveTokenReply::CopyOff),
        },
        DriveTokenPurpose::ContinueUpload { account } => {
            let account = parse(&account)?;
            match copy().await? {
                DriveCopy::On { keeper } if keeper == account => Ok(keeper),
                DriveCopy::On { .. } => Err(DriveTokenReply::KeeperChanged),
                DriveCopy::Off => Err(DriveTokenReply::CopyOff),
            }
        }
    })
}

/// Why Google gave no narrowed token.
pub(crate) enum TokenRefusal {
    /// Only a new sign-in fixes the grant.
    NeedsAuth(AuthProblem),
    /// Google's token endpoint could not be reached; it says nothing about the grant.
    Unreachable,
}

/// A token narrowed to `scope`, with the account's Drive connection moved by Google's answer.
/// The archive's token route and the stream's Drive clients both ask through here.
pub(crate) async fn recorded_token(
    accounts: &GoogleAccounts,
    account: &str,
    client: &OAuthClient,
    refresh_token: &SecretValue,
    scope: &str,
) -> Result<NarrowedAccessToken, TokenRefusal> {
    match client
        .narrowed_access_token(refresh_token.expose(), scope)
        .await
    {
        Ok(token) => {
            let authorized = SourceConnectionEvent::Authorized {
                at: Timestamp::now(),
            };
            record(accounts, account, authorized).await;
            Ok(token)
        }
        Err(SourceError::NeedsAuth { problem }) => {
            record(accounts, account, auth_lost(problem)).await;
            Err(TokenRefusal::NeedsAuth(problem))
        }
        // The detail can quote Google's reply, so it stays out of the message.
        Err(SourceError::Fault { .. }) => {
            let failed = SourceConnectionEvent::CheckFailed {
                fault: PullFault::Network,
                at: Timestamp::now(),
            };
            record(accounts, account, failed).await;
            Err(TokenRefusal::Unreachable)
        }
        // A token refresh reads no cursor, so this says nothing about the grant.
        Err(SourceError::CursorExpired) => Err(TokenRefusal::Unreachable),
    }
}

fn unreachable_google() -> ApiError {
    ApiError::new(
        ErrorCode::Unavailable,
        "Google's token endpoint cannot be reached.",
    )
}

pub(crate) fn auth_lost(problem: AuthProblem) -> SourceConnectionEvent {
    SourceConnectionEvent::AuthLost {
        problem,
        at: Timestamp::now(),
    }
}

/// Moves the account's Drive connection. A failed write does not change the token reply: the
/// archive step and the player need the token more than Settings needs the state, and the next
/// request writes again.
pub(crate) async fn record(accounts: &GoogleAccounts, account: &str, event: SourceConnectionEvent) {
    match accounts.record_drive_event(account, &event).await {
        Ok(Some(write)) if write.before.kind() != write.after.kind() => {
            log_drive_moved(write.before, write.after);
        }
        Ok(Some(_) | None) => {}
        Err(error) => log_drive_unrecorded(error.kind()),
    }
}

fn log_drive_moved(before: SourceConnection, after: SourceConnection) {
    tracing::info!(
        lifecycle.name = "drive_connection",
        lifecycle.from = <&'static str>::from(before.kind()),
        lifecycle.to = <&'static str>::from(after.kind()),
        "the Google Drive connection moved"
    );
}

fn log_drive_unrecorded(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "the Google Drive connection state was not written; the next token request writes it"
    );
}

/// The reply with `Cache-Control: no-store`, so no proxy or client cache keeps a token.
fn not_stored(reply: DriveTokenReply) -> Response {
    (
        [(CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(reply),
    )
        .into_response()
}
