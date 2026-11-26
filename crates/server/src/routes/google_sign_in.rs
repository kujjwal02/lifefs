//! The Google OAuth client and the sign-in the app starts. Settings stores the client, starts a
//! sign-in, opens the consent URL in the browser, and polls the sign-in's state. The PKCE
//! loopback listener runs in the server process on 127.0.0.1; one sign-in is open at a time.
//! No reply and no log line holds the client secret, a code or a token.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use jiff::Timestamp;
use lifefs_core::GoogleUse;
use lifefs_google_accounts::sign_in_flow::{RefusalReason, SignInState};
use lifefs_google_accounts::uses::grant_of;
use lifefs_google_accounts::{ClientWrite, OAuthClientState};
use lifefs_google_oauth::SignInRequest;
use lifefs_settings::SecretValue;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::checked_key;
use super::google_accounts::{RevokeView, google_uses_schema};
use super::google_routes::{accounts_failure, parse_use};
use crate::api_error::{ApiError, ErrorCode, body_refused, path_refused};
use crate::app::AppState;

/// Whether the OAuth client is stored. Never the secret.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "client", rename_all = "snake_case")]
pub enum OAuthClientView {
    Set {
        client_id: String,
    },
    /// The id is stored, its secret is not: no sign-in can start.
    SecretMissing {
        client_id: String,
    },
    NotSet,
}

/// A Desktop-app OAuth client from the owner's Google Cloud project.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OAuthClientInput {
    /// Ends in `.apps.googleusercontent.com`.
    pub client_id: String,
    /// Zeroized when the request ends, so the secret does not stay in freed memory.
    #[schema(value_type = String)]
    pub client_secret: Zeroizing<String>,
}

/// What storing the client did to the signed-in accounts.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum OAuthClientChangeView {
    /// The same id: the secret was stored again, and every grant stays.
    #[serde(rename = "same_client")]
    Same,
    /// No client was stored before: nothing was dropped.
    #[serde(rename = "first_client")]
    First,
    /// Another id: every refresh token was dropped with its grant, because Google issued them
    /// to the old client, then each account's grant was revoked at Google, except a grant
    /// meeting-capture shares. The accounts, their uses and the Drive copy stay; each account
    /// signs in again.
    #[serde(rename = "new_client")]
    New {
        /// How the revoke went: the worst account's outcome.
        revoke: RevokeView,
        /// The accounts whose grant may still be valid at Google. The owner removes lifefs for
        /// each at myaccount.google.com/connections.
        unrevoked_accounts: Vec<String>,
        /// Accounts whose grant meeting-capture shares under the old client, dropped here but
        /// left at Google: a revoke would end meeting-capture's access.
        left_at_google_count: usize,
    },
}

/// The Google OAuth client the server signs in with.
#[utoipa::path(
    get,
    path = "/google/oauth-client",
    tag = "google",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Whether the client is stored", body = OAuthClientView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 500, description = "The settings could not be read", body = ApiError),
    )
)]
pub async fn get_oauth_client(
    State(app): State<AppState>,
) -> Result<Json<OAuthClientView>, ApiError> {
    let state = app
        .google
        .oauth_client_state()
        .await
        .map_err(accounts_failure)?;
    Ok(Json(match state {
        OAuthClientState::Set { client_id } => OAuthClientView::Set { client_id },
        OAuthClientState::SecretMissing { client_id } => {
            OAuthClientView::SecretMissing { client_id }
        }
        OAuthClientState::NotSet => OAuthClientView::NotSet,
    }))
}

/// Stores the OAuth client. Another id drops every refresh token.
///
/// It then revokes each grant at Google, except a grant meeting-capture shares.
#[utoipa::path(
    put,
    path = "/google/oauth-client",
    tag = "google",
    security(("bearer" = [])),
    request_body = OAuthClientInput,
    responses(
        (status = 200, description = "Stored", body = OAuthClientChangeView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 409, description = "The settings changed while saving", body = ApiError),
        (status = 422, description = "The id does not end in .apps.googleusercontent.com, or the secret is empty", body = ApiError),
        (status = 500, description = "The settings store failed", body = ApiError),
    )
)]
pub async fn put_oauth_client(
    State(app): State<AppState>,
    body: Result<Json<OAuthClientInput>, JsonRejection>,
) -> Result<Json<OAuthClientChangeView>, ApiError> {
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    if input.client_secret.trim().is_empty() {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "client_secret must not be empty.",
        ));
    }
    let secret = SecretValue::new(input.client_secret.to_string());
    let written = app
        .google
        .set_oauth_client(input.client_id, &secret)
        .await
        .map_err(accounts_failure)?;
    Ok(Json(match written {
        ClientWrite::SameClient => OAuthClientChangeView::Same,
        ClientWrite::FirstClient => OAuthClientChangeView::First,
        ClientWrite::NewClient(revoked) => OAuthClientChangeView::New {
            revoke: revoked.revoke.into(),
            unrevoked_accounts: revoked.unrevoked_accounts,
            left_at_google_count: revoked.left_at_google_count,
        },
    }))
}

/// The uses to sign in for, and the account to preset on Google's chooser.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInInput {
    /// Uses of `calendar`, `drive_playback`. Each asked use is switched on.
    #[schema(schema_with = google_uses_schema)]
    pub uses: Vec<String>,
    /// Uses whose scopes the sign-in asks without switching them on, as a `needs_sign_in` reply
    /// names them. `uses` and this together name one or more uses.
    #[serde(default)]
    #[schema(schema_with = google_uses_schema)]
    pub scopes_only: Vec<String>,
    /// An email Google's account chooser opens on. Without it Google shows the chooser.
    pub login_hint: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StartedSignInView {
    pub sign_in_id: Uuid,
    /// Google's consent page. The app opens it in the browser.
    pub consent_url: String,
    /// When the server stops waiting for Google's page, in UTC.
    pub expires_at: Timestamp,
}

/// Starts a sign-in. A sign-in still waiting stops.
#[utoipa::path(
    post,
    path = "/google/sign-ins",
    tag = "google",
    security(("bearer" = [])),
    request_body = SignInInput,
    responses(
        (status = 200, description = "Started; poll its state", body = StartedSignInView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 409, description = "The OAuth client is not stored", body = ApiError),
        (status = 422, description = "No use, an unknown use, or a login_hint that is no email", body = ApiError),
        (status = 500, description = "The Google HTTP client could not be set up", body = ApiError),
        (status = 503, description = "No loopback port could be bound, or the database cannot be reached", body = ApiError),
    )
)]
pub async fn start_sign_in(
    State(app): State<AppState>,
    body: Result<Json<SignInInput>, JsonRejection>,
) -> Result<Json<StartedSignInView>, ApiError> {
    let Json(input) = body.map_err(|rejection| body_refused(&rejection))?;
    let (request, turn_on) = sign_in_request(input)?;
    let started = app
        .sign_ins
        .start(app.google.clone(), request, turn_on)
        .await
        .map_err(accounts_failure)?;
    Ok(Json(StartedSignInView {
        sign_in_id: started.id,
        consent_url: started.consent_url.to_string(),
        expires_at: started.expires_at,
    }))
}

/// The request to start, and the uses its sign-in switches on.
fn sign_in_request(input: SignInInput) -> Result<(SignInRequest, Vec<GoogleUse>), ApiError> {
    let parsed = |texts: &[String]| {
        let mut uses = texts
            .iter()
            .map(|text| parse_use(text))
            .collect::<Result<Vec<GoogleUse>, ApiError>>()?;
        uses.sort_unstable();
        uses.dedup();
        Ok::<_, ApiError>(uses)
    };
    let turn_on = parsed(&input.uses)?;
    let mut asked = turn_on.clone();
    asked.extend(parsed(&input.scopes_only)?);
    asked.sort_unstable();
    asked.dedup();
    if asked.is_empty() {
        return Err(ApiError::new(
            ErrorCode::InvalidParams,
            "uses and scopes_only together must name one or more of: calendar, drive_playback.",
        ));
    }
    if let Some(hint) = &input.login_hint {
        checked_key("login_hint", hint, 254)?;
        if !hint.contains('@') {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                "login_hint must be an email address.",
            ));
        }
    }
    let request = SignInRequest {
        grants: asked.into_iter().map(grant_of).collect(),
        login_hint: input.login_hint,
    };
    Ok((request, turn_on))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct SignInPath {
    pub sign_in_id: Uuid,
}

/// Why a sign-in ended without an account.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReasonView {
    /// The owner pressed Cancel on Google's page.
    Denied,
    GoogleError,
    TokenExchangeFailed,
    /// Google sent no refresh token. Removing lifefs at myaccount.google.com/connections and
    /// signing in again makes Google send one.
    NoRefreshToken,
    EmailUnreadable,
    NotStored,
    /// The OAuth client changed while the owner was on Google's page. Sign in again.
    ClientChanged,
}

/// One sign-in's state.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SignInStateView {
    Waiting,
    SignedIn {
        email: String,
        /// Every scope Google granted. A scope the owner unticked is missing here.
        scopes: Vec<String>,
    },
    Refused {
        reason: RefusalReasonView,
    },
    /// No redirect came within 5 minutes.
    Expired,
}

/// The state of the sign-in `sign_in_id`.
#[utoipa::path(
    get,
    path = "/google/sign-ins/{sign_in_id}",
    tag = "google",
    security(("bearer" = [])),
    params(SignInPath),
    responses(
        (status = 200, description = "The sign-in's state", body = SignInStateView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "Not the latest sign-in, or the server restarted", body = ApiError),
        (status = 422, description = "sign_in_id is not a UUID", body = ApiError),
    )
)]
pub async fn sign_in_state(
    State(app): State<AppState>,
    path: Result<Path<SignInPath>, PathRejection>,
) -> Result<Json<SignInStateView>, ApiError> {
    let Path(path) = path.map_err(|rejection| path_refused(&rejection))?;
    let state = app.sign_ins.state(path.sign_in_id).ok_or_else(|| {
        ApiError::new(
            ErrorCode::NotFound,
            "No sign-in has this id. Start a new one.",
        )
    })?;
    Ok(Json(match state {
        SignInState::Waiting => SignInStateView::Waiting,
        SignInState::SignedIn {
            email,
            granted_scopes,
        } => SignInStateView::SignedIn {
            email,
            scopes: granted_scopes,
        },
        SignInState::Refused { reason } => SignInStateView::Refused {
            reason: refusal_view(reason),
        },
        SignInState::Expired => SignInStateView::Expired,
    }))
}

const fn refusal_view(reason: RefusalReason) -> RefusalReasonView {
    match reason {
        RefusalReason::Denied => RefusalReasonView::Denied,
        RefusalReason::GoogleError => RefusalReasonView::GoogleError,
        RefusalReason::TokenExchangeFailed => RefusalReasonView::TokenExchangeFailed,
        RefusalReason::NoRefreshToken => RefusalReasonView::NoRefreshToken,
        RefusalReason::EmailUnreadable => RefusalReasonView::EmailUnreadable,
        RefusalReason::NotStored => RefusalReasonView::NotStored,
        RefusalReason::ClientChanged => RefusalReasonView::ClientChanged,
    }
}
