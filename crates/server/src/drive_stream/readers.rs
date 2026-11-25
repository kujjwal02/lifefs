//! The Drive clients the stream route reads with, one per token scope. Each token is narrowed to
//! the files it must read: `drive.file` for the archive lifefs uploaded, `drive.readonly` only
//! for meeting-capture's uploads, which `drive.file` cannot open. The archive step's own token
//! (`POST /google/drive/token`) stays `drive.file`.
//!
//! A client keeps its access token until Drive refuses it, then asks [`GrantTokens`] for a new
//! one once. So a seek costs no token request. The cache holds at most one client per scope and
//! replaces nothing: a refused token is renewed inside the client.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use lifefs_media_archive::{AccessTokenSource, DriveClient, DriveError, TokenRenewal};
use lifefs_settings::SettingsService;
use lifefs_source_sdk::SourceError;
use lifefs_store::Store;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::routes::drive_token::{DRIVE_FILE_SCOPE, drive_grant, google_client};

/// Reads every file in the owner's Drive, never writes.
const DRIVE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";

/// The token scope that reads one streamed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriveReadScope {
    /// A file lifefs archived: `drive.file` opens it.
    ArchiveFiles,
    /// A file meeting-capture uploaded with its own OAuth client: only `drive.readonly` opens it.
    AnyFile,
}

impl DriveReadScope {
    const fn url(self) -> &'static str {
        match self {
            Self::ArchiveFiles => DRIVE_FILE_SCOPE,
            Self::AnyFile => DRIVE_READONLY_SCOPE,
        }
    }
}

/// Whether the Google grant lets the app stream meeting-capture's Drive uploads, from the last
/// `drive.readonly` token request since the server started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveStreamAccess {
    /// No `drive.readonly` token was asked for since the server started.
    Unchecked,
    Granted,
    /// The grant lacks `drive.readonly`, or Google refused it: the owner signs in to Drive again.
    NeedsSignIn,
}

/// Why no Drive client could be made.
pub enum ReadRefusal {
    /// Only a new Drive sign-in fixes the grant.
    NeedsSignIn,
    /// The settings, the OAuth client or Google's token endpoint failed; the reply says which.
    Failed(ApiError),
}

/// The token requests of one scope, and the access state they move.
struct GrantTokens {
    secrets: Arc<SettingsService<Store>>,
    scope: DriveReadScope,
    access: Arc<RwLock<DriveStreamAccess>>,
}

impl GrantTokens {
    /// A new access token narrowed to the scope. The token passes through memory only.
    async fn token(&self) -> Result<String, ReadRefusal> {
        let settings = self.secrets.settings().await.map_err(|_error| {
            ReadRefusal::Failed(ApiError::new(
                ErrorCode::Internal,
                "The settings could not be read.",
            ))
        })?;
        let grant = drive_grant(&self.secrets, &settings)
            .await
            .map_err(ReadRefusal::Failed)?;
        let Some(refresh_token) = grant.refresh_token else {
            self.record(DriveStreamAccess::NeedsSignIn);
            return Err(ReadRefusal::NeedsSignIn);
        };
        let client = google_client(&self.secrets, settings.google.client_id)
            .await
            .map_err(ReadRefusal::Failed)?;
        match client
            .narrowed_access_token(refresh_token.expose(), self.scope.url())
            .await
        {
            Ok(token) => {
                self.record(DriveStreamAccess::Granted);
                Ok(token.access_token.secret().clone())
            }
            Err(SourceError::NeedsAuth { .. }) => {
                log_grant_refused();
                self.record(DriveStreamAccess::NeedsSignIn);
                Err(ReadRefusal::NeedsSignIn)
            }
            // The detail can quote Google's reply, so it stays out of the message.
            Err(SourceError::Fault { .. } | SourceError::CursorExpired) => {
                Err(ReadRefusal::Failed(ApiError::new(
                    ErrorCode::Unavailable,
                    "Google's token endpoint cannot be reached.",
                )))
            }
        }
    }

    /// Only the `drive.readonly` outcome is the stream access Settings shows; the archive scope
    /// has the Drive connection of `GET /google/drive/connection`.
    fn record(&self, access: DriveStreamAccess) {
        if self.scope == DriveReadScope::AnyFile {
            *self.access.write().unwrap_or_else(PoisonError::into_inner) = access;
        }
    }
}

impl AccessTokenSource for GrantTokens {
    fn renew(&self) -> TokenRenewal<'_> {
        Box::pin(async move {
            self.token().await.map_err(|refusal| match refusal {
                ReadRefusal::NeedsSignIn => DriveError::SignInAgain,
                ReadRefusal::Failed(_reply) => DriveError::Network {
                    message: "no new Drive access token could be had".to_owned(),
                },
            })
        })
    }
}

fn log_grant_refused() {
    tracing::info!(
        error.kind = "drive_stream.needs_sign_in",
        "the Google grant gives no Drive token for streaming"
    );
}

/// The stream route's Drive clients and the stream access state.
pub struct DriveReaders {
    secrets: Arc<SettingsService<Store>>,
    clients: Mutex<HashMap<DriveReadScope, Arc<DriveClient>>>,
    access: Arc<RwLock<DriveStreamAccess>>,
}

impl DriveReaders {
    #[must_use]
    pub fn new(secrets: Arc<SettingsService<Store>>) -> Self {
        Self {
            secrets,
            clients: Mutex::default(),
            access: Arc::new(RwLock::new(DriveStreamAccess::Unchecked)),
        }
    }

    #[must_use]
    pub fn access(&self) -> DriveStreamAccess {
        *self.access.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a Drive refusal that only a new sign-in fixes.
    pub fn note_refusal(&self, scope: DriveReadScope, error: &DriveError) {
        let is_sign_in_needed = matches!(
            error,
            DriveError::SignInAgain | DriveError::AccessTokenExpired
        );
        if is_sign_in_needed && scope == DriveReadScope::AnyFile {
            *self.access.write().unwrap_or_else(PoisonError::into_inner) =
                DriveStreamAccess::NeedsSignIn;
        }
    }

    /// The Drive client of `scope`, made with a new token the first time. Two first requests at
    /// once may each ask a token; the later client is kept, and both work.
    pub async fn reader(&self, scope: DriveReadScope) -> Result<Arc<DriveClient>, ReadRefusal> {
        if let Some(client) = self.cached(scope) {
            return Ok(client);
        }
        let tokens = Arc::new(GrantTokens {
            secrets: Arc::clone(&self.secrets),
            scope,
            access: Arc::clone(&self.access),
        });
        let access_token = tokens.token().await?;
        let root_folder = self
            .secrets
            .settings()
            .await
            .map_err(|_error| {
                ReadRefusal::Failed(ApiError::new(
                    ErrorCode::Internal,
                    "The settings could not be read.",
                ))
            })?
            .drive
            .root_folder;
        let client = DriveClient::with_access_token(access_token, root_folder, tokens).map_err(
            |_error| {
                ReadRefusal::Failed(ApiError::new(
                    ErrorCode::Internal,
                    "The Drive client could not be set up.",
                ))
            },
        )?;
        let client = Arc::new(client);
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(scope, Arc::clone(&client));
        Ok(client)
    }

    fn cached(&self, scope: DriveReadScope) -> Option<Arc<DriveClient>> {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&scope)
            .cloned()
    }
}
