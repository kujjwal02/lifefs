//! Asks lifefs-server for a short-lived Google Drive access token, as the desktop job host does.
//! The server holds the refresh token and the OAuth client secret; this process holds one access
//! token in memory for one command, and asks again when Drive refuses it. A renewal names the
//! account of the first token, so one command never spans two Drives.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use lifefs_core::GoogleEmail;
use lifefs_media_archive::{AccessTokenSource, DriveClient, DriveError, TokenRenewal};
use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::config::CliConfig;
use crate::server_client::{ServerClient, refusal_text};

/// The server answers from its own Google call, which has a 30 s limit.
const GRANT_TIMEOUT: Duration = Duration::from_secs(45);

/// What a token request is for, as `POST /google/drive/token` takes it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "purpose", rename_all = "snake_case")]
pub(crate) enum DrivePurpose {
    /// The first token of an upload: the keeper's.
    NewUpload,
    /// A renewal in an upload that started with `account`'s token.
    ContinueUpload { account: GoogleEmail },
    /// A restore of a copy in `account`'s Drive.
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

/// The server's reply. No `Debug`: one variant holds a token.
#[derive(Deserialize)]
#[serde(tag = "grant", rename_all = "snake_case")]
enum DriveGrant {
    Granted {
        access_token: String,
        account: GoogleEmail,
        root_folder: String,
    },
    CopyOff,
    KeeperChanged,
    NeedsConsent {
        reason: String,
    },
}

/// One command's grants: the server link and the purpose of the first token.
pub(crate) struct DriveGrants {
    server: Arc<ServerClient>,
    purpose: DrivePurpose,
}

impl DriveGrants {
    /// # Errors
    /// The config or token file problem that stops a server request.
    pub(crate) fn connect(config: &CliConfig, purpose: DrivePurpose) -> anyhow::Result<Self> {
        Ok(Self {
            server: Arc::new(ServerClient::connect(config, GRANT_TIMEOUT)?),
            purpose,
        })
    }

    /// One grant request, and a Drive client on the token it gives.
    ///
    /// # Errors
    /// The server's refusal, a Drive copy that is off, a keeper change, or a Google sign-in
    /// that needs the owner.
    pub(crate) async fn drive(&self) -> anyhow::Result<DriveClient> {
        match request(&self.server, &self.purpose).await? {
            DriveGrant::Granted {
                access_token,
                account,
                root_folder,
            } => {
                let pinned = Arc::new(PinnedGrant {
                    server: Arc::clone(&self.server),
                    purpose: self.purpose.renewal(account.clone()),
                });
                DriveClient::with_access_token(access_token, root_folder, account, pinned)
                    .context("the server's Drive grant is not usable")
            }
            DriveGrant::CopyOff => {
                anyhow::bail!("the Drive copy is off; turn it on in the settings first")
            }
            DriveGrant::KeeperChanged => {
                anyhow::bail!("the Drive account changed during the request; run the command again")
            }
            DriveGrant::NeedsConsent { reason } => anyhow::bail!(
                "Google gives no Drive access ({reason}); sign in again in the settings"
            ),
        }
    }
}

async fn request(server: &ServerClient, purpose: &DrivePurpose) -> anyhow::Result<DriveGrant> {
    let response = server
        .request(Method::POST, &["google", "drive", "token"])?
        .json(purpose)
        .send()
        .await
        .context("lifefs-server cannot be reached; check LIFEFS_SERVER_URL")?;
    if !response.status().is_success() {
        anyhow::bail!("{}", refusal_text(response).await);
    }
    response
        .json::<DriveGrant>()
        .await
        .context("the server's Drive grant is not a reply this build can read")
}

/// The token source of one client: the run's purpose, pinned to its first account.
struct PinnedGrant {
    server: Arc<ServerClient>,
    purpose: DrivePurpose,
}

impl AccessTokenSource for PinnedGrant {
    fn renew(&self) -> TokenRenewal<'_> {
        Box::pin(async move {
            match request(&self.server, &self.purpose).await {
                Ok(DriveGrant::Granted { access_token, .. }) => Ok(access_token),
                Ok(DriveGrant::NeedsConsent { .. }) => Err(DriveError::SignInAgain),
                Ok(DriveGrant::CopyOff | DriveGrant::KeeperChanged) => {
                    Err(DriveError::AccessTokenExpired)
                }
                // The error text names the server's refusal, never the token.
                Err(error) => Err(DriveError::Network {
                    message: format!("the Drive grant failed: {error}"),
                }),
            }
        })
    }
}
