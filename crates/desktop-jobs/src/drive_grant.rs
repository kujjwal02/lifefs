//! Asks the lifefs server for a short-lived Google Drive access token. The server holds the
//! refresh token and the OAuth client secret; this process holds one access token in memory
//! for one run, and asks again when Drive refuses it. Nothing here logs, and no error carries
//! the token or a reply body.

use std::sync::Arc;
use std::time::Duration;

use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{
    AccessTokenSource, ArchiveError, DriveClient, DriveError, TokenRenewal,
};
use serde::Deserialize;

use crate::error::DesktopJobError;

const TOKEN_ROUTE: &str = "google/drive/token";

/// The server answers from its own Google call, which has a 30 s limit.
const GRANT_TIMEOUT: Duration = Duration::from_secs(45);

/// Where the archive step asks for its Drive token.
#[derive(Debug, Clone)]
pub(crate) struct DriveGrantClient {
    token_url: url::Url,
    device_token: DeviceTokenFile,
}

/// The server's reply to `POST /google/drive/token`. No `Debug`: one variant holds a token.
#[derive(Deserialize)]
#[serde(tag = "grant", rename_all = "snake_case")]
enum DriveGrant {
    Granted {
        access_token: String,
        root_folder: String,
    },
    /// The setting `media.archive_enabled` is off.
    ArchiveOff,
    NeedsConsent {
        reason: DriveConsentProblem,
    },
}

/// What the server's grant gives one run.
#[derive(Debug)]
pub(crate) enum DriveAccess {
    /// A client that renews its token through the server when Drive refuses it.
    Granted(DriveClient),
    /// The setting `media.archive_enabled` is off.
    ArchiveOff,
    NeedsConsent {
        reason: DriveConsentProblem,
    },
}

/// Why the server's Google grant gives no Drive token. Only a sign-in by the owner clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveConsentProblem {
    NotSignedIn,
    MissingScope,
    Revoked,
    ClientRefused,
}

impl std::fmt::Display for DriveConsentProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotSignedIn => "no Google account is signed in",
            Self::MissingScope => "the Google sign-in has no Drive access",
            Self::Revoked => "Google refused the stored sign-in",
            Self::ClientRefused => "Google refused the OAuth client",
        })
    }
}

impl DriveGrantClient {
    /// `server` is the lifefs server's base URL. No request is sent here.
    ///
    /// # Errors
    ///
    /// Returns `ServerUrl` when `server` is not a URL.
    pub fn new(server: &str, device_token: DeviceTokenFile) -> Result<Self, DesktopJobError> {
        let invalid = |source| DesktopJobError::ServerUrl {
            raw: server.to_owned(),
            source,
        };
        let token_url = url::Url::parse(server)
            .map_err(invalid)?
            .join(TOKEN_ROUTE)
            .map_err(invalid)?;
        Ok(Self {
            token_url,
            device_token,
        })
    }

    /// One grant request, and a Drive client on the token it gives.
    ///
    /// # Errors
    ///
    /// As [`Self::request`], and `Archive` when the server sent a blank token or root folder.
    pub(crate) async fn drive(&self) -> Result<DriveAccess, DesktopJobError> {
        match self.request().await? {
            DriveGrant::ArchiveOff => Ok(DriveAccess::ArchiveOff),
            DriveGrant::NeedsConsent { reason } => Ok(DriveAccess::NeedsConsent { reason }),
            DriveGrant::Granted {
                access_token,
                root_folder,
            } => DriveClient::with_access_token(access_token, root_folder, Arc::new(self.clone()))
                .map(DriveAccess::Granted)
                .map_err(|error| ArchiveError::Drive(error).into()),
        }
    }

    /// One request. The device token file is read each time, so a device paired again while
    /// the host runs sends its new token.
    ///
    /// # Errors
    ///
    /// Returns `DeviceToken` when the token file is not usable, `DeviceTokenRefused` when the
    /// server refuses the token, or `DriveGrant` when the server cannot be reached, answers with
    /// another failure status, or sends a reply this build cannot read.
    async fn request(&self) -> Result<DriveGrant, DesktopJobError> {
        let device_token = self
            .device_token
            .read()
            .map_err(|problem| DesktopJobError::DeviceToken { problem })?;
        let http = reqwest::Client::builder()
            // A redirect would carry the device token to another host.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(GRANT_TIMEOUT)
            .build()
            .map_err(grant_failure)?;
        let response = http
            .post(self.token_url.clone())
            .bearer_auth(device_token.reveal())
            .send()
            .await
            .map_err(grant_failure)?;
        let status = response.status();
        if matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(DesktopJobError::DeviceTokenRefused);
        }
        if !status.is_success() {
            return Err(DesktopJobError::DriveGrant {
                detail: format!("the server answered {status}"),
            });
        }
        response.json::<DriveGrant>().await.map_err(grant_failure)
    }
}

impl AccessTokenSource for DriveGrantClient {
    fn renew(&self) -> TokenRenewal<'_> {
        Box::pin(async move {
            match self.request().await {
                Ok(DriveGrant::Granted { access_token, .. }) => Ok(access_token),
                Ok(DriveGrant::NeedsConsent { .. }) => Err(DriveError::SignInAgain),
                // The owner turned the archive off during the run. The token stays expired, the run
                // ends as passing, and the next run's grant skips the archive.
                Ok(DriveGrant::ArchiveOff) => Err(DriveError::AccessTokenExpired),
                // The run ends and is tried again; its next grant request meets the same failure
                // and maps it as the first request of a run does.
                Err(error) => Err(DriveError::Network {
                    message: format!("the Drive grant failed: {}", error.kind()),
                }),
            }
        })
    }
}

fn grant_failure(error: reqwest::Error) -> DesktopJobError {
    // `without_url` keeps the server address out of the log. A JSON error names a field or a
    // position, never a value.
    DesktopJobError::DriveGrant {
        detail: error.without_url().to_string(),
    }
}
