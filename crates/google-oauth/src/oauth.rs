//! The Google OAuth client and the refresh-token exchange. From mc `crates/pipeline/src/google.rs`
//! (`OAuthClient`:76, `access_token`:515), on the async reqwest client.

use std::time::Duration;

use lifefs_source_sdk::{AuthProblem, PullFault, SourceError};
use oauth2::basic::{BasicClient, BasicErrorResponseType, BasicTokenResponse};
use oauth2::{
    AccessToken, AuthUrl, ClientId, ClientSecret, EndpointNotSet, EndpointSet, RefreshToken,
    RequestTokenError, RevocationUrl, Scope, TokenResponse as _, TokenUrl, reqwest,
};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) type ConfiguredClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointSet, EndpointSet>;

/// The "Desktop app" OAuth client from Google Cloud Console, with the HTTP client every Google
/// call uses. `Debug` shows the client id only.
#[derive(Clone)]
pub struct OAuthClient {
    pub(crate) oauth: ConfiguredClient,
    pub(crate) http: reqwest::Client,
}

/// An access token for one scope. `Debug` hides the token (`AccessToken` redacts itself).
#[derive(Debug, Clone)]
pub struct NarrowedAccessToken {
    pub access_token: AccessToken,
    /// How long Google says the token lives. `None` when the reply does not say.
    pub expires_in: Option<Duration>,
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

    /// The OAuth client id. Not secret: it is in every consent URL.
    #[must_use]
    pub fn client_id(&self) -> &str {
        self.oauth.client_id().as_str()
    }

    /// The HTTP client every Google call uses: no redirects, a 30 second timeout. The calendar
    /// source reads events with it.
    #[must_use]
    pub const fn http(&self) -> &reqwest::Client {
        &self.http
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
        let revocation_url = RevocationUrl::new(REVOKE_URL.to_owned())
            .map_err(|_| OAuthClientError::Endpoint("revocation"))?;
        let oauth = BasicClient::new(ClientId::new(client_id))
            .set_client_secret(ClientSecret::new(client_secret))
            .set_auth_uri(auth_url)
            .set_revocation_url(revocation_url)
            .set_token_uri(token_url);
        let http = reqwest::Client::builder()
            // The token endpoint must not redirect a code or a refresh token anywhere else.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()?;
        Ok(Self { oauth, http })
    }

    /// A fresh access token with every scope of the grant, and the scopes Google's reply lists,
    /// for reading the account a token belongs to. Crate-only, so no other crate mints a token
    /// that opens more than one scope; [`Self::narrowed_access_token`] is the one public way.
    ///
    /// # Errors
    /// [`SourceError::NeedsAuth`] when Google refuses the grant or the client, and
    /// [`SourceError::Fault`] for a network failure or a token endpoint that refused or
    /// sent an unreadable reply.
    pub(crate) async fn access_token_with_scopes(
        &self,
        refresh_token: &RefreshToken,
    ) -> Result<(AccessToken, Vec<String>), SourceError> {
        let token = self.refreshed(refresh_token, None).await?;
        let granted_scopes = token
            .scopes()
            .map(|scopes| scopes.iter().map(|scope| scope.to_string()).collect())
            .unwrap_or_default();
        Ok((token.access_token().clone(), granted_scopes))
    }

    /// The scopes Google lists for the grant behind `refresh_token`, from one refresh whose
    /// access token is dropped. `None` when the reply lists no scopes: Google may leave the
    /// list out, and the caller then keeps what it knew.
    ///
    /// # Errors
    /// As [`Self::access_token_with_scopes`].
    pub async fn granted_scopes(
        &self,
        refresh_token: &str,
    ) -> Result<Option<Vec<String>>, SourceError> {
        let refresh_token = RefreshToken::new(refresh_token.to_owned());
        let token = self.refreshed(&refresh_token, None).await?;
        Ok(token
            .scopes()
            .map(|scopes| scopes.iter().map(|scope| scope.to_string()).collect()))
    }

    /// A fresh access token that opens `scope` only, however wide the grant is. A grant
    /// without `scope` is [`SourceError::NeedsAuth`] with [`AuthProblem::MissingScope`].
    ///
    /// # Errors
    /// As [`Self::access_token_with_scopes`].
    pub async fn narrowed_access_token(
        &self,
        refresh_token: &str,
        scope: &str,
    ) -> Result<NarrowedAccessToken, SourceError> {
        let refresh_token = RefreshToken::new(refresh_token.to_owned());
        let token = self
            .refreshed(&refresh_token, Some(Scope::new(scope.to_owned())))
            .await?;
        // Google lists the scopes of the new token. A list without `scope` is a token that
        // cannot do the caller's job.
        let is_scope_missing = token
            .scopes()
            .is_some_and(|granted| !granted.iter().any(|held| held.as_str() == scope));
        if is_scope_missing {
            return Err(SourceError::NeedsAuth {
                problem: AuthProblem::MissingScope,
            });
        }
        Ok(NarrowedAccessToken {
            access_token: token.access_token().clone(),
            expires_in: token.expires_in(),
        })
    }

    async fn refreshed(
        &self,
        refresh_token: &RefreshToken,
        scope: Option<Scope>,
    ) -> Result<BasicTokenResponse, SourceError> {
        let mut request = self.oauth.exchange_refresh_token(refresh_token);
        if let Some(scope) = scope {
            request = request.add_scope(scope);
        }
        let token = request.request_async(&self.http).await;
        match token {
            Ok(token) => Ok(token),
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
