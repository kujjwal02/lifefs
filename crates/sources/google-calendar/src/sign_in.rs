//! Sign-in through the browser: authorization code with PKCE and a loopback redirect. From mc
//! `crates/pipeline/src/google.rs` (`sign_in`:253, `await_redirect`), with axum serving the
//! redirect in place of mc's hand-written HTTP reader.

use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use oauth2::{
    AuthorizationCode, CsrfToken, PkceCodeChallenge, RedirectUrl, RefreshToken, Scope,
    TokenResponse as _,
};
use serde::Deserialize;
use subtle::ConstantTimeEq as _;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use url::Url;

use crate::oauth::OAuthClient;
use crate::scopes::{CALENDAR_EVENTS_READONLY, DRIVE_FILE, DRIVE_READONLY};

const IDENTITY_SCOPES: [&str; 2] = ["openid", "email"];
const USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const SIGN_IN_TIMEOUT: Duration = Duration::from_mins(5);

/// A finished sign-in. The caller stores the refresh token as a secret. `Debug` hides it.
pub struct SignedIn {
    pub account: String,
    pub refresh_token: String,
    /// Every scope Google granted, as its reply listed them. The owner may untick some.
    pub granted_scopes: Vec<String>,
}

/// The account a refresh token belongs to, and the scopes its grant holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantOwner {
    pub account: String,
    pub granted_scopes: Vec<String>,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("SignedIn").finish_non_exhaustive()
    }
}

/// What a sign-in asks Google for, beside the account's email. Each grant is its own sign-in
/// with its own refresh token, so the calendar sign-in never asks for Drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoogleGrant {
    /// Read the calendar's events.
    Calendar,
    /// Read and write the files lifefs made in Drive (the call media archive), and read the rest
    /// of Drive to play recordings stored there.
    Drive,
}

impl GoogleGrant {
    /// Every scope the sign-in asks for, beside the identity scopes.
    const fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Calendar => &[CALENDAR_EVENTS_READONLY],
            Self::Drive => &[DRIVE_FILE, DRIVE_READONLY],
        }
    }

    /// The scope without which the sign-in fails. The owner may untick the others: without
    /// `drive.readonly` the archive still works, and only playback from Drive asks for a new
    /// sign-in.
    const fn required_scope(self) -> &'static str {
        match self {
            Self::Calendar => CALENDAR_EVENTS_READONLY,
            Self::Drive => DRIVE_FILE,
        }
    }
}

impl std::fmt::Display for GoogleGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Calendar => "calendar",
            Self::Drive => "Drive",
        })
    }
}

/// Messages carry no token, code or account email.
#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("could not listen for Google's redirect on 127.0.0.1: {0}")]
    Listen(std::io::Error),
    #[error("could not open the browser: {0}")]
    OpenBrowser(String),
    #[error("sign-in was not finished within 5 minutes")]
    TimedOut,
    #[error("Google sign-in was refused: {reason}")]
    Refused { reason: String },
    #[error("Google token request failed: {0}")]
    TokenRequest(String),
    #[error(
        "Google sent no refresh token; remove lifefs at myaccount.google.com/connections and sign in again"
    )]
    NoRefreshToken,
    #[error("Google did not grant {0} access; sign in again and tick the {0} box")]
    NotGranted(GoogleGrant),
    #[error("could not read the account email: {0}")]
    UserInfo(String),
    /// A refresh token given to [`account_of`] could not be used. Names the fault, not the token.
    #[error("Google refused the refresh token: {0}")]
    RefreshRefused(lifefs_source_sdk::SourceError),
}

/// Signs one account in for `grant`. `open_browser` gets the consent URL; the caller also shows
/// it, so a sign-in works when no browser opens. Waits up to 5 minutes for the redirect.
///
/// # Errors
/// [`SignInError`] when the user refuses, the time runs out, or a request fails.
pub async fn sign_in(
    client: &OAuthClient,
    grant: GoogleGrant,
    open_browser: impl FnOnce(&Url) -> Result<(), String>,
) -> Result<SignedIn, SignInError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(SignInError::Listen)?;
    let port = listener.local_addr().map_err(SignInError::Listen)?.port();
    let redirect_url = RedirectUrl::new(format!("http://127.0.0.1:{port}/"))
        .map_err(|error| SignInError::Listen(std::io::Error::other(error)))?;
    let oauth = client.oauth.clone().set_redirect_uri(redirect_url);

    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
    let scopes = grant
        .scopes()
        .iter()
        .copied()
        .chain(IDENTITY_SCOPES)
        .map(|scope| Scope::new(scope.to_owned()));
    let (auth_url, state) = oauth
        .authorize_url(CsrfToken::new_random)
        .add_scopes(scopes)
        .add_extra_param("access_type", "offline")
        // Consent each time, so Google sends a refresh token even for an account it has seen.
        .add_extra_param("prompt", "select_account consent")
        .set_pkce_challenge(pkce_challenge)
        .url();
    open_browser(&auth_url).map_err(SignInError::OpenBrowser)?;
    let code = await_redirect(listener, state.secret().clone()).await?;

    let token = oauth
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(pkce_verifier)
        .request_async(&client.http)
        .await
        .map_err(|error| SignInError::TokenRequest(error.to_string()))?;
    // Google's consent screen lets the user untick the box and still sign in.
    let granted_scopes: Vec<String> = token
        .scopes()
        .map(|scopes| scopes.iter().map(|scope| scope.to_string()).collect())
        .unwrap_or_default();
    let is_granted = granted_scopes
        .iter()
        .any(|scope| scope == grant.required_scope());
    if !is_granted {
        return Err(SignInError::NotGranted(grant));
    }
    let refresh_token = token
        .refresh_token()
        .ok_or(SignInError::NoRefreshToken)?
        .secret()
        .clone();
    let account = account_email(client, token.access_token().secret()).await?;
    Ok(SignedIn {
        account,
        refresh_token,
        granted_scopes,
    })
}

/// The account a refresh token belongs to and the scopes of its grant: one refresh, whose reply
/// lists the scopes, then the userinfo read that a browser sign-in uses. A token imported from
/// another app on the same OAuth client is checked this way before it is stored.
///
/// # Errors
/// [`SignInError::RefreshRefused`] when the refresh fails, [`SignInError::UserInfo`] when the
/// email cannot be read, such as for a token granted without the `email` scope.
pub async fn account_of(
    client: &OAuthClient,
    refresh_token: &str,
) -> Result<GrantOwner, SignInError> {
    let (access_token, granted_scopes) = client
        .access_token_with_scopes(&RefreshToken::new(refresh_token.to_owned()))
        .await
        .map_err(SignInError::RefreshRefused)?;
    let account = account_email(client, access_token.secret()).await?;
    Ok(GrantOwner {
        account,
        granted_scopes,
    })
}

#[derive(Deserialize)]
struct UserInfo {
    email: String,
}

async fn account_email(client: &OAuthClient, access_token: &str) -> Result<String, SignInError> {
    let failed = |error: oauth2::reqwest::Error| SignInError::UserInfo(error.to_string());
    let body = client
        .http
        .get(USERINFO_URL)
        .bearer_auth(access_token)
        .send()
        .await
        .and_then(oauth2::reqwest::Response::error_for_status)
        .map_err(failed)?
        .bytes()
        .await
        .map_err(failed)?;
    let user_info: UserInfo =
        serde_json::from_slice(&body).map_err(|error| SignInError::UserInfo(error.to_string()))?;
    Ok(user_info.email)
}

/// The query Google's redirect carries. Google adds fields such as `scope` and `authuser`, so
/// unknown fields are ignored here.
#[derive(Deserialize)]
struct RedirectQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Clone)]
struct RedirectState {
    expected_state: String,
    finished: mpsc::Sender<Result<String, SignInError>>,
}

async fn await_redirect(
    listener: TcpListener,
    expected_state: String,
) -> Result<String, SignInError> {
    let (finished, mut outcome) = mpsc::channel(1);
    let router = Router::new()
        .route("/", get(answer_redirect))
        .with_state(RedirectState {
            expected_state,
            finished,
        });
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                // A dropped sender also stops the server.
                stopped.await.ok();
            })
            .await
    });
    let received = tokio::time::timeout(SIGN_IN_TIMEOUT, outcome.recv()).await;
    // The browser already has its page; the server only needs to stop.
    stop.send(()).ok();
    server.await.ok();
    match received {
        Ok(Some(outcome)) => outcome,
        Ok(None) | Err(_) => Err(SignInError::TimedOut),
    }
}

// Requests that are not the redirect, such as a favicon fetch or one with the wrong state, get
// 404 and the wait goes on.
async fn answer_redirect(
    State(redirect): State<RedirectState>,
    Query(query): Query<RedirectQuery>,
) -> (StatusCode, &'static str) {
    let is_expected_state = query.state.as_deref().is_some_and(|state| {
        bool::from(state.as_bytes().ct_eq(redirect.expected_state.as_bytes()))
    });
    if !is_expected_state {
        return (StatusCode::NOT_FOUND, "Not found.");
    }
    let outcome = match (query.code, query.error) {
        (_, Some(reason)) => Err(SignInError::Refused { reason }),
        (Some(code), None) => Ok(code),
        (None, None) => Err(SignInError::Refused {
            reason: "the redirect carried no code".to_owned(),
        }),
    };
    let reply = match &outcome {
        Ok(_) => (
            StatusCode::OK,
            "Signed in to lifefs. You can close this tab.",
        ),
        Err(_) => (
            StatusCode::BAD_REQUEST,
            "Sign-in failed. Go back to lifefs for the reason.",
        ),
    };
    // A second redirect after the first finished has no reader; the first one won.
    redirect.finished.try_send(outcome).ok();
    reply
}
