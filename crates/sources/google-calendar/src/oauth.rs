//! The Google OAuth client and the refresh-token exchange. From mc `crates/pipeline/src/google.rs`
//! (`OAuthClient`:76, `access_token`:515), on the async reqwest client.

use std::time::Duration;

use lifefs_source_sdk::{AuthProblem, PullFault, SourceError};
use oauth2::basic::{BasicClient, BasicErrorResponseType};
use oauth2::{
    AccessToken, AuthUrl, ClientId, ClientSecret, EndpointNotSet, EndpointSet, RefreshToken,
    RequestTokenError, TokenResponse as _, TokenUrl, reqwest,
};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub(crate) const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) type ConfiguredClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

/// The "Desktop app" OAuth client from Google Cloud Console, with the HTTP client every Google
/// call uses. `Debug` shows the client id only.
#[derive(Clone)]
pub struct OAuthClient {
    pub(crate) oauth: ConfiguredClient,
    pub(crate) http: reqwest::Client,
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthClientError {
    #[error("Google OAuth endpoint {0} is not a URL")]
    Endpoint(&'static str),
    #[error("could not set up the HTTP client: {0}")]
    Http(#[from] reqwest::Error),
}

impl OAuthClient {
    /// # Errors
    /// [`OAuthClientError`] when the HTTP client cannot be built.
    pub fn new(client_id: String, client_secret: String) -> Result<Self, OAuthClientError> {
        Self::with_token_url(client_id, client_secret, TOKEN_URL)
    }

    /// A client whose refresh requests go to `token_url`, for live runs against a local fake of
    /// Google's token endpoint.
    ///
    /// # Errors
    /// [`OAuthClientError`] when `token_url` is not a URL or the HTTP client cannot be built.
    pub fn with_token_url(
        client_id: String,
        client_secret: String,
        token_url: &str,
    ) -> Result<Self, OAuthClientError> {
        let auth_url =
            AuthUrl::new(AUTH_URL.to_owned()).map_err(|_| OAuthClientError::Endpoint("auth"))?;
        let token_url =
            TokenUrl::new(token_url.to_owned()).map_err(|_| OAuthClientError::Endpoint("token"))?;
        let oauth = BasicClient::new(ClientId::new(client_id))
            .set_client_secret(ClientSecret::new(client_secret))
            .set_auth_uri(auth_url)
            .set_token_uri(token_url);
        let http = reqwest::Client::builder()
            // The token endpoint must not redirect a code or a refresh token anywhere else.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()?;
        Ok(Self { oauth, http })
    }

    /// A fresh access token. Never opens a browser: a refused refresh token is
    /// [`SourceError::NeedsAuth`].
    pub(crate) async fn access_token(
        &self,
        refresh_token: &RefreshToken,
    ) -> Result<AccessToken, SourceError> {
        let token = self
            .oauth
            .exchange_refresh_token(refresh_token)
            .request_async(&self.http)
            .await;
        match token {
            Ok(token) => Ok(token.access_token().clone()),
            Err(RequestTokenError::ServerResponse(response)) => {
                // A revoked grant, an expired one (a consent screen in Testing ends them after
                // 7 days), or a client that changed since sign-in. None clears by itself.
                let problem = match response.error() {
                    BasicErrorResponseType::InvalidGrant => Some(AuthProblem::Revoked),
                    BasicErrorResponseType::InvalidClient
                    | BasicErrorResponseType::UnauthorizedClient => {
                        Some(AuthProblem::ClientRefused)
                    }
                    BasicErrorResponseType::InvalidScope => Some(AuthProblem::MissingScope),
                    BasicErrorResponseType::InvalidRequest
                    | BasicErrorResponseType::UnsupportedGrantType
                    | BasicErrorResponseType::Extension(_) => None,
                };
                Err(match problem {
                    Some(problem) => SourceError::NeedsAuth { problem },
                    None => SourceError::Fault {
                        fault: PullFault::Service,
                        detail: format!("token endpoint refused: {}", response.error()),
                    },
                })
            }
            // A dropped network clears by itself.
            Err(RequestTokenError::Request(error)) => Err(SourceError::Fault {
                fault: PullFault::Network,
                detail: error.to_string(),
            }),
            // Google answers every refusal with a JSON error, so an unparsable reply comes from
            // an outage or a proxy.
            Err(RequestTokenError::Parse(..) | RequestTokenError::Other(_)) => {
                Err(SourceError::Fault {
                    fault: PullFault::Service,
                    detail: "the token endpoint sent an unreadable reply".to_owned(),
                })
            }
        }
    }
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OAuthClient")
            .field("client_id", &self.oauth.client_id().as_str())
            .finish_non_exhaustive()
    }
}
