//! The Google Drive v3 client: the access token and its renewal, retries and the reply rules. From mc
//! `crates/pipeline/src/drive.rs`, on the async HTTP client. A log line here names an error kind
//! and a wait, never a URL: a request URL can hold an upload session, which is a credential.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use backon::{ExponentialBuilder, Retryable as _};
use oauth2::AccessToken;
use reqwest::{RequestBuilder, Response, StatusCode};
use serde::Deserialize;

use lifefs_core::GoogleEmail;

use crate::error::DriveError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A read that waits longer than this for the next byte fails, so a stalled transfer ends.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const METADATA_TIMEOUT: Duration = Duration::from_secs(30);

/// A fault that clears by itself is tried this many more times, waiting 1 s, 2 s, 4 s and so on
/// up to 32 s with jitter: about a minute in all, so a short outage passes inside one job run.
const RETRY_TIMES: usize = 5;
const RETRY_MIN_DELAY: Duration = Duration::from_secs(1);
const RETRY_MAX_DELAY: Duration = Duration::from_secs(32);
/// A player's read is tried once more after a short wait. The player asks again on its own, so
/// a long wait would only hold a seek.
const PLAYBACK_RETRY_TIMES: usize = 1;
const PLAYBACK_RETRY_DELAY: Duration = Duration::from_millis(500);

/// How long a request waits out a fault that clears by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retries {
    /// An archive, restore or erase job: about a minute in all.
    Job,
    /// A player's ranged read: one quick try more.
    Playback,
}

/// One signed-in account's Drive, with one short-lived access token at a time. `Root` says what
/// the client may do: [`ArchiveFolder`] writes the archive under its top folder, [`ReadOnly`]
/// only reads files by id or under a known folder and has no folder or write operation.
/// `Debug` hides the token.
pub struct DriveClient<Root = ArchiveFolder> {
    pub(crate) http: reqwest::Client,
    access_token: RwLock<AccessToken>,
    token_source: Arc<dyn AccessTokenSource>,
    pub(crate) root: Root,
}

/// The archive's top folder in My Drive, the setting `drive.root_folder`, in the Drive of the
/// account the token opens. Only a client that writes the archive has one. `Debug` leaves the
/// account out, so no log line carries it.
#[derive(Clone, PartialEq, Eq)]
pub struct ArchiveFolder {
    name: String,
    account: GoogleEmail,
}

impl ArchiveFolder {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Debug for ArchiveFolder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ArchiveFolder")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A client that only reads, as the stream route's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadOnly;

/// A Drive client with no folder or write operation.
pub type DriveReader = DriveClient<ReadOnly>;

/// A new access token on its way, from [`AccessTokenSource::renew`].
pub type TokenRenewal<'source> =
    Pin<Box<dyn Future<Output = Result<String, DriveError>> + Send + 'source>>;

/// Where a [`DriveClient`] gets a new access token when Drive refuses the one it holds, as when
/// an archive run outlives the token's hour. The caller owns the grant: this crate never holds a
/// refresh token.
pub trait AccessTokenSource: Send + Sync {
    /// A new short-lived access token. The error ends the request that met the refusal:
    /// [`DriveError::SignInAgain`] when only the owner can fix the grant, and
    /// [`DriveError::Network`] for a fault that may pass.
    fn renew(&self) -> TokenRenewal<'_>;
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    errors: Vec<ErrorReason>,
}

#[derive(Deserialize)]
struct ErrorReason {
    #[serde(default)]
    reason: String,
}

impl DriveClient {
    /// `access_token` is the short-lived token the server's `POST /google/drive/token`
    /// returned for `account`; `root_folder` is the setting `drive.root_folder`. A receipt names
    /// `account`, and an erase reads a missing folder as erased only in the Drive that holds
    /// it. When Drive refuses the token,
    /// the client asks `token_source` for a new one and sends the request once more. No request
    /// is sent here.
    ///
    /// # Errors
    /// [`DriveError::Other`] when the HTTP client cannot be built or `root_folder` is blank,
    /// [`DriveError::AccessTokenExpired`] when `access_token` is blank.
    pub fn with_access_token(
        access_token: String,
        root_folder: String,
        account: GoogleEmail,
        token_source: Arc<dyn AccessTokenSource>,
    ) -> Result<Self, DriveError> {
        if access_token.trim().is_empty() {
            return Err(DriveError::AccessTokenExpired);
        }
        if root_folder.trim().is_empty() {
            return Err(DriveError::Other {
                message: "drive.root_folder must not be blank".to_owned(),
            });
        }
        let root = ArchiveFolder {
            name: root_folder,
            account,
        };
        Self::build(access_token, root, token_source)
    }

    /// The account whose Drive the token opens.
    #[must_use]
    pub const fn account(&self) -> &GoogleEmail {
        &self.root.account
    }
}

impl DriveReader {
    /// A client that reads Drive files and never writes, so it needs no `drive.root_folder`.
    ///
    /// # Errors
    /// As [`DriveClient::with_access_token`], less the root folder check.
    pub fn for_reading(
        access_token: String,
        token_source: Arc<dyn AccessTokenSource>,
    ) -> Result<Self, DriveError> {
        if access_token.trim().is_empty() {
            return Err(DriveError::AccessTokenExpired);
        }
        Self::build(access_token, ReadOnly, token_source)
    }
}

impl<Root> DriveClient<Root> {
    fn build(
        access_token: String,
        root: Root,
        token_source: Arc<dyn AccessTokenSource>,
    ) -> Result<Self, DriveError> {
        let http = reqwest::Client::builder()
            // Drive answers each call directly. A redirect would carry the bearer token.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build()
            .map_err(|error| DriveError::Other {
                message: format!("HTTP client setup: {}", error.without_url()),
            })?;
        Ok(Self {
            http,
            access_token: RwLock::new(AccessToken::new(access_token)),
            token_source,
            root,
        })
    }

    /// Sends a Drive API request with the bearer token, and again after a fault that clears by
    /// itself (a network fault, a 5xx, a rate limit). A refused token is renewed once and the
    /// request sent again. `request` builds the request anew for each try. `what` names the
    /// thing a 404 says is missing.
    pub(crate) async fn call(
        &self,
        what: &'static str,
        request: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response, DriveError> {
        self.call_with(what, Retries::Job, request).await
    }

    /// [`Self::call`] with the retries of `retries`.
    pub(crate) async fn call_with(
        &self,
        what: &'static str,
        retries: Retries,
        request: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response, DriveError> {
        match self.send(what, retries, &request).await {
            Err(DriveError::AccessTokenExpired) => {
                self.renew_token().await?;
                self.send(what, retries, &request).await
            }
            sent => sent,
        }
    }

    async fn send(
        &self,
        what: &'static str,
        retries: Retries,
        request: &impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response, DriveError> {
        let send = || async {
            let access_token = self
                .access_token
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let response = request(&self.http)
                .bearer_auth(access_token.secret())
                .send()
                .await
                .map_err(network_error)?;
            accepted(response, what).await
        };
        let policy = match retries {
            Retries::Job => retry_policy(),
            Retries::Playback => ExponentialBuilder::default()
                .with_min_delay(PLAYBACK_RETRY_DELAY)
                .with_max_delay(PLAYBACK_RETRY_DELAY)
                .with_max_times(PLAYBACK_RETRY_TIMES),
        };
        send.retry(policy)
            .when(is_transient)
            .notify(log_retry)
            .await
    }

    async fn renew_token(&self) -> Result<(), DriveError> {
        let renewed = self.token_source.renew().await?;
        if renewed.trim().is_empty() {
            return Err(DriveError::AccessTokenExpired);
        }
        // A token is one value; a panic elsewhere cannot leave it half-written.
        *self
            .access_token
            .write()
            .unwrap_or_else(PoisonError::into_inner) = AccessToken::new(renewed);
        tracing::info!("Drive refused the access token; a new one was granted");
        Ok(())
    }
}

impl<Root: std::fmt::Debug> std::fmt::Debug for DriveClient<Root> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DriveClient")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

pub(crate) fn retry_policy() -> ExponentialBuilder {
    ExponentialBuilder::default()
        .with_min_delay(RETRY_MIN_DELAY)
        .with_max_delay(RETRY_MAX_DELAY)
        .with_max_times(RETRY_TIMES)
        .with_jitter()
}

/// Only a fault that clears by itself is tried again. An expired token needs a new one first.
pub(crate) fn is_transient(error: &DriveError) -> bool {
    match error {
        DriveError::Network { .. } => true,
        DriveError::AccessTokenExpired
        | DriveError::SignInAgain
        | DriveError::QuotaExceeded
        | DriveError::NotFound { .. }
        | DriveError::Trashed
        | DriveError::RangeNotSatisfiable { .. }
        | DriveError::MalformedReply { .. }
        | DriveError::Other { .. } => false,
    }
}

pub(crate) fn log_retry(error: &DriveError, wait: Duration) {
    tracing::info!(
        error.kind = error.kind(),
        retry.delay_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
        "a Drive request failed with a fault that clears by itself; it is sent again"
    );
}

/// Passes a 2xx through and turns every other status into a [`DriveError`]. The message holds
/// the status and Google's reason code, never the reply body.
pub(crate) async fn accepted(
    response: Response,
    what: &'static str,
) -> Result<Response, DriveError> {
    if response.status().is_success() {
        return Ok(response);
    }
    Err(refusal(response, what).await)
}

/// The [`DriveError`] for a reply that is not a success.
pub(crate) async fn refusal(response: Response, what: &'static str) -> DriveError {
    let status = response.status();
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        let content_range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        return DriveError::RangeNotSatisfiable { content_range };
    }
    let reason = response
        .json::<ErrorBody>()
        .await
        .ok()
        .and_then(|body| body.error.errors.into_iter().next())
        .map(|first| first.reason)
        .unwrap_or_default();
    match (status, reason.as_str()) {
        (StatusCode::NOT_FOUND, _) => DriveError::NotFound { what },
        // `call` renews the token once and sends again.
        (StatusCode::UNAUTHORIZED, _) => DriveError::AccessTokenExpired,
        (StatusCode::FORBIDDEN, "insufficientPermissions" | "insufficientFilePermissions") => {
            DriveError::SignInAgain
        }
        (StatusCode::FORBIDDEN, "storageQuotaExceeded" | "quotaExceeded") => {
            DriveError::QuotaExceeded
        }
        (StatusCode::TOO_MANY_REQUESTS, _)
        | (StatusCode::FORBIDDEN, "rateLimitExceeded" | "userRateLimitExceeded") => {
            DriveError::Network {
                message: format!("rate limited ({status})"),
            }
        }
        (status, _) if status.is_server_error() => DriveError::Network {
            message: format!("Drive answered {status}"),
        },
        (status, reason) => DriveError::Other {
            message: format!("{status} {reason}"),
        },
    }
}

/// A JSON reply that does not decode is no fault that clears by itself; a body cut off on the
/// way is.
pub(crate) fn reply_error(error: reqwest::Error) -> DriveError {
    if error.is_decode() {
        DriveError::Other {
            message: format!(
                "Drive sent a reply that does not decode: {}",
                error.without_url()
            ),
        }
    } else {
        network_error(error)
    }
}

pub(crate) fn network_error(error: reqwest::Error) -> DriveError {
    // `without_url`: an upload session URL is a credential.
    DriveError::Network {
        message: error.without_url().to_string(),
    }
}
