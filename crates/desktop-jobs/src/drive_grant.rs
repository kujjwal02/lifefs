//! Asks the lifefs server for a short-lived Google Drive access token. The server holds the
//! refresh token and the OAuth client secret; this process holds one access token in memory
//! for one run, and asks again when Drive refuses it. A run keeps the account of its first
//! token: a renewal names it, so one run never spans two Drives. Nothing here logs. A failed
//! request is a `ServerFailure`, which carries no token, URL or reply body.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::GoogleEmail;
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::{
    AccessTokenSource, ArchiveError, DriveClient, DriveError, TokenRenewal,
};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::server_failure::ServerFailure;

const TOKEN_ROUTE: &str = "google/drive/token";

/// The server answers from its own Google call, which has a 30 s limit.
const GRANT_TIMEOUT: Duration = Duration::from_secs(45);

/// Where the archive step asks for its Drive token.
#[derive(Debug, Clone)]
pub(crate) struct DriveGrantClient {
    token_url: url::Url,
    device_token: DeviceTokenFile,
}

/// What a token request is for, as `POST /google/drive/token` takes it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "purpose", rename_all = "snake_case")]
pub(crate) enum DrivePurpose {
    /// The first token of an archive run: the keeper's.
    NewUpload,
    /// A renewal in an archive run that started with `account`'s token.
    ContinueUpload { account: GoogleEmail },
    /// An erase, restore or verify of a copy in `account`'s Drive.
    StoredFiles { account: GoogleEmail },
}

impl DrivePurpose {
    /// The purpose of a renewal for a run whose first token opened `account`.
    fn renewal(&self, account: GoogleEmail) -> Self {
        match self {
            Self::NewUpload | Self::ContinueUpload { .. } => Self::ContinueUpload { account },
            Self::StoredFiles { .. } => Self::StoredFiles { account },
        }
    }
}

/// The server's reply to `POST /google/drive/token`. No `Debug`: one variant holds a token.
#[derive(Deserialize)]
#[serde(tag = "grant", rename_all = "snake_case")]
enum DriveGrant {
    Granted {
        access_token: String,
        account: GoogleEmail,
        root_folder: String,
    },
    /// The Drive copy is off: a new upload or its renewal has no Drive to go to.
    CopyOff,
    /// A renewal for an account that is no longer the keeper.
    KeeperChanged,
    NeedsConsent {
        reason: DriveConsentProblem,
    },
}

/// What the server's grant gives one run.
#[derive(Debug)]
pub(crate) enum DriveAccess {
    /// A client for the account the server named, which renews its token for that account
    /// through the server when Drive refuses it.
    Granted(DriveClient),
    /// The Drive copy is off.
    CopyOff,
    /// The keeper changed since the run's first token.
    KeeperChanged,
    NeedsConsent {
        reason: DriveConsentProblem,
    },
}

/// The token source of one run's client: the run's purpose, pinned to its first account.
struct PinnedGrant {
    grants: DriveGrantClient,
    purpose: DrivePurpose,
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

    /// One grant request for `purpose`, and a Drive client on the token it gives, whose
    /// renewals name the account the server gave.
    ///
    /// # Errors
    ///
    /// As [`Self::request`], and `Archive` when the server sent a blank token or root folder.
    pub(crate) async fn drive(
        &self,
        purpose: &DrivePurpose,
    ) -> Result<DriveAccess, DesktopJobError> {
        match self.request(purpose).await? {
            DriveGrant::CopyOff => Ok(DriveAccess::CopyOff),
            DriveGrant::KeeperChanged => Ok(DriveAccess::KeeperChanged),
            DriveGrant::NeedsConsent { reason } => Ok(DriveAccess::NeedsConsent { reason }),
            DriveGrant::Granted {
                access_token,
                account,
                root_folder,
            } => {
                let pinned = Arc::new(PinnedGrant {
                    grants: self.clone(),
                    purpose: purpose.renewal(account.clone()),
                });
                DriveClient::with_access_token(access_token, root_folder, account, pinned)
                    .map(DriveAccess::Granted)
                    .map_err(|error| ArchiveError::Drive(error).into())
            }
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
    async fn request(&self, purpose: &DrivePurpose) -> Result<DriveGrant, DesktopJobError> {
        let device_token = self
            .device_token
            .read()
            .map_err(|problem| DesktopJobError::DeviceToken { problem })?;
        let http = reqwest::Client::builder()
            // A redirect would carry the device token to another host.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(GRANT_TIMEOUT)
            .build()
            .map_err(|error| grant_failure(&error))?;
        let response = http
            .post(self.token_url.clone())
            .bearer_auth(device_token.reveal())
            .json(purpose)
            .send()
            .await
            .map_err(|error| grant_failure(&error))?;
        let status = response.status();
        if matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(DesktopJobError::DeviceTokenRefused);
        }
        if !status.is_success() {
            return Err(DesktopJobError::DriveGrant {
                failure: ServerFailure::Status(status.as_u16()),
            });
        }
        response
            .json::<DriveGrant>()
            .await
            .map_err(|error| grant_failure(&error))
    }
}

impl AccessTokenSource for PinnedGrant {
    fn renew(&self) -> TokenRenewal<'_> {
        Box::pin(async move {
            match self.grants.request(&self.purpose).await {
                Ok(DriveGrant::Granted { access_token, .. }) => Ok(access_token),
                Ok(DriveGrant::NeedsConsent { .. }) => Err(DriveError::SignInAgain),
                // The owner turned the copy off or chose another keeper during the run. The
                // token stays expired, the run ends as passing, and the next run's first grant
                // skips the archive or starts over in the new keeper's Drive.
                Ok(DriveGrant::CopyOff | DriveGrant::KeeperChanged) => {
                    Err(DriveError::AccessTokenExpired)
                }
                // The run ends and is tried again; its next grant request meets the same failure
                // and maps it as the first request of a run does.
                Err(error) => Err(DriveError::Network {
                    message: format!("the Drive grant failed: {}", error.kind()),
                }),
            }
        })
    }
}

fn grant_failure(error: &reqwest::Error) -> DesktopJobError {
    DesktopJobError::DriveGrant {
        failure: ServerFailure::of(error),
    }
}
