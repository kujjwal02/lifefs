//! Revoking a refresh token at Google, when the owner removes an account. Google ends the whole
//! grant, so every token of the account for this OAuth client stops working. oauth2's RFC 7009
//! request sends the token in the form body, never in the URL.

use oauth2::RevocationErrorResponseType;
use oauth2::basic::BasicErrorResponseType;
use oauth2::{RefreshToken, RequestTokenError, StandardRevocableToken};

use crate::oauth::OAuthClient;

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

impl OAuthClient {
    /// Revokes the grant `refresh_token` belongs to.
    ///
    /// # Errors
    /// [`RevokeError`] for a network failure, or a reply other than success or `invalid_token`.
    pub async fn revoke(&self, refresh_token: &str) -> Result<Revocation, RevokeError> {
        let token =
            StandardRevocableToken::RefreshToken(RefreshToken::new(refresh_token.to_owned()));
        let request = self
            .oauth
            .revoke_token(token)
            .map_err(|_error| RevokeError::Refused)?;
        match request.request_async(&self.http).await {
            Ok(()) => Ok(Revocation::Revoked),
            Err(RequestTokenError::ServerResponse(reply)) => match reply.error() {
                RevocationErrorResponseType::Basic(BasicErrorResponseType::Extension(code))
                    if code == "invalid_token" =>
                {
                    Ok(Revocation::AlreadyInvalid)
                }
                RevocationErrorResponseType::Basic(_)
                | RevocationErrorResponseType::UnsupportedTokenType => Err(RevokeError::Refused),
            },
            Err(RequestTokenError::Request(_)) => Err(RevokeError::Unreachable),
            Err(RequestTokenError::Parse(..) | RequestTokenError::Other(_)) => {
                Err(RevokeError::Refused)
            }
        }
    }
}
