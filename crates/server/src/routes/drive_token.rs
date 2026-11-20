//! `POST /google/drive/token`: a short-lived Google access token for the `drive.file` scope, so
//! the desktop's archive step can upload while the refresh token and the OAuth client secret
//! stay on the server. Nothing is stored and nothing is logged: the token passes through memory
//! only, and a failure reply never carries Google's error text.

use std::num::NonZeroU32;

use axum::Json;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse as _, Response};
use governor::{DefaultDirectRateLimiter, Quota};
use lifefs_core::AuthProblem;
use lifefs_settings::{SecretSlot, SecretValue, Settings};
use lifefs_source_google_calendar::OAuthClient;
use lifefs_source_sdk::SourceError;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// The token sees only the files the app created. The server narrows each token to this scope,
/// so the archive step needs no other sign-in.
const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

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

/// What the desktop's archive step may do now. No `Debug`: one variant holds a token.
#[derive(Serialize, ToSchema)]
#[serde(tag = "grant", rename_all = "snake_case")]
pub enum DriveTokenReply {
    Granted {
        /// Opens `drive.file` only. Never stored; sent to Google's Drive API as a bearer token.
        access_token: String,
        /// Seconds until Google refuses the token. Absent when Google did not say.
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_in_s: Option<u64>,
        /// The setting `drive.root_folder`: the top folder in My Drive for the uploads.
        root_folder: String,
    },
    /// The setting `media.archive_enabled` is off. No secret was read.
    ArchiveOff,
    /// The owner must sign in to Google with Drive access before a call can be archived.
    NeedsConsent { reason: DriveConsentProblem },
}

/// Why the stored Google grant cannot give a Drive token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveConsentProblem {
    /// No refresh token is stored for the Drive account or a calendar account.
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

/// A short-lived Drive access token for the archive step. Device tokens open it.
#[utoipa::path(
    post,
    path = "/google/drive/token",
    tag = "google",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A token, or why there is none: the archive is off or the owner must sign in with Drive access", body = DriveTokenReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 409, description = "The Google OAuth client id or secret is not set", body = ApiError),
        (status = 429, description = "Too many token requests in the last minute", body = ApiError),
        (status = 503, description = "Google's token endpoint cannot be reached", body = ApiError),
    )
)]
pub async fn drive_token(State(app): State<AppState>) -> Result<Response, ApiError> {
    if app.drive_tokens.0.check().is_err() {
        return Err(ApiError::new(
            ErrorCode::Busy,
            "Too many Drive token requests. Try again in a minute.",
        ));
    }
    let settings =
        app.settings.settings().await.map_err(|_error| {
            ApiError::new(ErrorCode::Internal, "The settings could not be read.")
        })?;
    if !settings.media.archive_enabled {
        return Ok(not_stored(DriveTokenReply::ArchiveOff));
    }
    let Some(refresh_token) = stored_refresh_token(&app, &settings).await? else {
        return Ok(not_stored(DriveTokenReply::NeedsConsent {
            reason: DriveConsentProblem::NotSignedIn,
        }));
    };
    let client = google_client(&app, settings.google.client_id).await?;
    let narrowed = client
        .narrowed_access_token(refresh_token.expose(), DRIVE_FILE_SCOPE)
        .await;
    let reply = match narrowed {
        Ok(token) => DriveTokenReply::Granted {
            access_token: token.access_token.secret().clone(),
            expires_in_s: token.expires_in.map(|lifetime| lifetime.as_secs()),
            root_folder: settings.drive.root_folder,
        },
        Err(SourceError::NeedsAuth { problem }) => DriveTokenReply::NeedsConsent {
            reason: problem.into(),
        },
        // The detail can quote Google's reply, so it stays out of the message.
        Err(SourceError::Fault { .. } | SourceError::CursorExpired) => {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "Google's token endpoint cannot be reached.",
            ));
        }
    };
    Ok(not_stored(reply))
}

/// The Drive account's refresh token. With none stored, the first calendar account's: its grant
/// gives a Drive token only when the owner signed in with `drive.file`.
async fn stored_refresh_token(
    app: &AppState,
    settings: &Settings,
) -> Result<Option<SecretValue>, ApiError> {
    let drive_slot = settings
        .drive
        .account
        .clone()
        .map(|account| SecretSlot::DriveRefreshToken { account });
    let calendar_slot = settings
        .google
        .accounts
        .first()
        .cloned()
        .map(|account| SecretSlot::GoogleRefreshToken { account });
    for slot in drive_slot.into_iter().chain(calendar_slot) {
        let stored = app.settings.secret(&slot).await.map_err(|_error| {
            ApiError::new(
                ErrorCode::Internal,
                format!("The {} secret could not be read.", slot.kind()),
            )
        })?;
        if stored.is_some() {
            return Ok(stored);
        }
    }
    Ok(None)
}

async fn google_client(app: &AppState, client_id: Option<String>) -> Result<OAuthClient, ApiError> {
    let not_set = || {
        ApiError::new(
            ErrorCode::Conflict,
            "The Google OAuth client id or its google_client_secret secret is not set.",
        )
    };
    let client_id = client_id.ok_or_else(not_set)?;
    let client_secret = app
        .settings
        .secret(&SecretSlot::GoogleClientSecret)
        .await
        .map_err(|_error| {
            ApiError::new(
                ErrorCode::Internal,
                "The google_client_secret secret could not be read.",
            )
        })?
        .ok_or_else(not_set)?;
    OAuthClient::new(client_id, client_secret.expose().to_owned()).map_err(|_error| {
        ApiError::new(
            ErrorCode::Internal,
            "The Google OAuth client could not be set up.",
        )
    })
}

/// The reply with `Cache-Control: no-store`, so no proxy or client cache keeps a token.
fn not_stored(reply: DriveTokenReply) -> Response {
    (
        [(CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(reply),
    )
        .into_response()
}
