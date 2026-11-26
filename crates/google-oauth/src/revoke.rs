//! Revoking a refresh token at Google. Google ends the whole grant, so every token of the account
//! for that OAuth client stops working. Google's revoke endpoint takes the token alone, with no
//! client credentials, so a token is revoked even when the client that issued it is gone.
//! Hand-written because oauth2's RFC 7009 request needs a configured client id. The token goes in
//! the form body, never in the URL.

use oauth2::reqwest;
use oauth2::reqwest::StatusCode;
use oauth2::reqwest::header::CONTENT_TYPE;
use serde::Deserialize;

use crate::oauth::{OAuthClientError, google_http};

const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// What Google said to a revoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    Revoked,
    /// Google answered `invalid_token`: it was revoked or expired already.
    AlreadyInvalid,
}

/// Why a revoke did not finish. Names the fault, never the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RevokeError {
    #[error("Google's revoke endpoint could not be reached")]
    Unreachable,
    #[error("Google's revoke endpoint refused the request or failed")]
    Refused,
}

impl RevokeError {
    /// The closed kind a log line names.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Unreachable => "google_revoke.unreachable",
            Self::Refused => "google_revoke.refused",
        }
    }
}

/// Google's error reply. Only the code is read.
#[derive(Deserialize)]
struct RevokeRefusal {
    error: String,
}

/// Google's revoke endpoint, on the HTTP client every Google call uses.
#[derive(Debug, Clone)]
pub struct RevokeEndpoint {
    http: reqwest::Client,
}

impl RevokeEndpoint {
    /// # Errors
    /// [`OAuthClientError::Http`] when the HTTP client cannot be built.
    pub fn new() -> Result<Self, OAuthClientError> {
        Ok(Self {
            http: google_http()?,
        })
    }

    /// Revokes the grant `refresh_token` belongs to.
    ///
    /// # Errors
    /// [`RevokeError`] for a network failure, or a reply other than success or `invalid_token`.
    pub async fn revoke(&self, refresh_token: &str) -> Result<Revocation, RevokeError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", refresh_token)
            .finish();
        let reply = self
            .http
            .post(REVOKE_URL)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|_error| RevokeError::Unreachable)?;
        if reply.status().is_success() {
            return Ok(Revocation::Revoked);
        }
        if reply.status() != StatusCode::BAD_REQUEST {
            return Err(RevokeError::Refused);
        }
        let reply_body = reply
            .bytes()
            .await
            .map_err(|_error| RevokeError::Unreachable)?;
        let refusal: RevokeRefusal =
            serde_json::from_slice(&reply_body).map_err(|_error| RevokeError::Refused)?;
        if refusal.error == "invalid_token" {
            Ok(Revocation::AlreadyInvalid)
        } else {
            Err(RevokeError::Refused)
        }
    }
}
