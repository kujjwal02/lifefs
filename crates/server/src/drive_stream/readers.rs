//! The Drive clients the stream route reads with, one per token scope, and the stream access
//! Settings shows. Each token is narrowed to the files it must read: `drive.file` for the archive
//! lifefs uploaded, `drive.readonly` only for meeting-capture's uploads, which `drive.file`
//! cannot open. The archive step's own token (`POST /google/drive/token`) stays `drive.file`.
//!
//! A client keeps its access token until Drive refuses it, then asks [`GrantTokens`] for a new
//! one once. So a seek costs no token request. The cache holds at most one client per scope and
//! replaces nothing: a refused token is renewed inside the client. Each token request moves the
//! Drive connection through the same writer as the archive's token route, so a grant Google
//! refuses shows in Settings as "Reconnect Google Drive".

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_core::AuthProblem;
use lifefs_media_archive::{AccessTokenSource, DriveError, DriveReader, TokenRenewal};
use lifefs_settings::{SecretKind, SecretValue, Settings, SettingsService};
use lifefs_source_google_calendar::scopes::{DRIVE_FILE, DRIVE_READONLY};
use lifefs_source_google_calendar::{NarrowedAccessToken, OAuthClient};
use lifefs_source_sdk::SourceError;
use lifefs_store::Store;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::call_port::call_failure;
use crate::media::MediaStore;
use crate::routes::drive_token::{
    DriveGrant, TokenRefusal, auth_lost, drive_grant, google_client, record, recorded_token,
};

/// A token narrowed to `scope`, with no write to the Drive connection: a refusal of a scope the
/// archive does not use says nothing about the archive's grant.
async fn unrecorded_token(
    client: &OAuthClient,
    refresh_token: &SecretValue,
    scope: &str,
) -> Result<NarrowedAccessToken, TokenRefusal> {
    client
        .narrowed_access_token(refresh_token.expose(), scope)
        .await
        .map_err(|error| match error {
            SourceError::NeedsAuth { problem } => TokenRefusal::NeedsAuth(problem),
            SourceError::Fault { .. } | SourceError::CursorExpired => TokenRefusal::Unreachable,
        })
}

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
            Self::ArchiveFiles => DRIVE_FILE,
            Self::AnyFile => DRIVE_READONLY,
        }
    }
}

/// Whether the Google grant lets the app stream meeting-capture's Drive uploads, from the scopes
/// the Drive sign-in recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveStreamAccess {
    /// The Drive sign-in granted `drive.readonly`.
    Granted,
    /// No Drive sign-in recorded `drive.readonly`: the grant predates the scope, the owner
    /// unticked it, or Drive uses a calendar grant. The owner signs in to Drive again.
    NeedsSignIn,
}

/// Why no Drive client could be made.
pub enum ReadRefusal {
    /// Only a new Drive sign-in fixes the grant.
    NeedsSignIn,
    /// The settings, the store, the OAuth client or Google's token endpoint failed. `cause` is
    /// the `error.kind` a log line names; `reply` says which to the caller.
    Failed {
        cause: &'static str,
        reply: ApiError,
    },
}

impl ReadRefusal {
    const fn failed(cause: &'static str) -> impl FnOnce(ApiError) -> Self {
        move |reply| Self::Failed { cause, reply }
    }
}

async fn read_settings(secrets: &SettingsService<Store>) -> Result<Settings, ReadRefusal> {
    secrets
        .settings()
        .await
        .map_err(|_error| ReadRefusal::Failed {
            cause: "drive_stream.settings_unreadable",
            reply: ApiError::new(ErrorCode::Internal, "The settings could not be read."),
        })
}

async fn read_grant(secrets: &SettingsService<Store>) -> Result<DriveGrant, ReadRefusal> {
    let settings = read_settings(secrets).await?;
    drive_grant(secrets, &settings)
        .await
        .map_err(ReadRefusal::failed("drive_stream.grant_unreadable"))
}

/// The token requests of one scope.
struct GrantTokens {
    secrets: Arc<SettingsService<Store>>,
    media: Arc<dyn MediaStore>,
    scope: DriveReadScope,
}

impl GrantTokens {
    /// A new access token narrowed to the scope. The token passes through memory only.
    async fn token(&self) -> Result<String, ReadRefusal> {
        let settings = read_settings(&self.secrets).await?;
        let grant = drive_grant(&self.secrets, &settings)
            .await
            .map_err(ReadRefusal::failed("drive_stream.grant_unreadable"))?;
        let account = grant.account.as_deref();
        let media = self.media.as_ref();
        let Some(stored) = grant.stored else {
            record(media, account, auth_lost(AuthProblem::NotSignedIn)).await;
            return Err(ReadRefusal::NeedsSignIn);
        };
        let client = google_client(&self.secrets, settings.google.client_id)
            .await
            .map_err(ReadRefusal::failed("drive_stream.oauth_client"))?;
        let scope = self.scope.url();
        // Only the archive scope's answer is the Drive connection's state, as in `note_refusal`.
        let token = match self.scope {
            DriveReadScope::ArchiveFiles => {
                recorded_token(media, account, &client, &stored.refresh_token, scope).await
            }
            DriveReadScope::AnyFile => {
                unrecorded_token(&client, &stored.refresh_token, scope).await
            }
        };
        match token {
            Ok(token) => Ok(token.access_token.secret().clone()),
            Err(TokenRefusal::NeedsAuth(_problem)) => {
                log_grant_refused();
                Err(ReadRefusal::NeedsSignIn)
            }
            Err(TokenRefusal::Unreachable) => Err(ReadRefusal::Failed {
                cause: "drive_stream.token_endpoint",
                reply: ApiError::new(
                    ErrorCode::Unavailable,
                    "Google's token endpoint cannot be reached.",
                ),
            }),
        }
    }
}

impl AccessTokenSource for GrantTokens {
    fn renew(&self) -> TokenRenewal<'_> {
        Box::pin(async move {
            self.token().await.map_err(|refusal| match refusal {
                ReadRefusal::NeedsSignIn => DriveError::SignInAgain,
                // The player only learns that Drive gave no bytes; the log names the cause.
                ReadRefusal::Failed { cause, .. } => {
                    log_renewal_failed(cause);
                    DriveError::Network {
                        message: "no new Drive access token could be had".to_owned(),
                    }
                }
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

fn log_renewal_failed(cause: &'static str) {
    tracing::warn!(
        error.kind = cause,
        "a Drive access token for streaming could not be renewed"
    );
}

/// The stream route's Drive clients and the stream access state.
pub struct DriveReaders {
    secrets: Arc<SettingsService<Store>>,
    media: Arc<dyn MediaStore>,
    clients: Mutex<HashMap<DriveReadScope, Arc<DriveReader>>>,
}

impl DriveReaders {
    #[must_use]
    pub fn new(secrets: Arc<SettingsService<Store>>, media: Arc<dyn MediaStore>) -> Self {
        Self {
            secrets,
            media,
            clients: Mutex::default(),
        }
    }

    /// Whether the stored grant can stream meeting-capture's uploads, from the scopes its Drive
    /// sign-in recorded. No Google request.
    pub async fn access(&self) -> Result<DriveStreamAccess, ReadRefusal> {
        let grant = read_grant(&self.secrets).await?;
        let (Some(account), Some(stored)) = (grant.account, grant.stored) else {
            return Ok(DriveStreamAccess::NeedsSignIn);
        };
        // Only a Drive sign-in records scopes; a calendar grant never asks for drive.readonly.
        if stored.kind != SecretKind::DriveRefreshToken {
            return Ok(DriveStreamAccess::NeedsSignIn);
        }
        let scopes = self
            .media
            .drive_grant_scopes(&account)
            .await
            .map_err(|error| ReadRefusal::Failed {
                cause: "drive_stream.scopes_unreadable",
                reply: call_failure(error),
            })?;
        let is_granted = scopes.is_some_and(|scopes| scopes.iter().any(|s| s == DRIVE_READONLY));
        Ok(if is_granted {
            DriveStreamAccess::Granted
        } else {
            DriveStreamAccess::NeedsSignIn
        })
    }

    /// Records a Drive refusal that only a new sign-in fixes. Only the archive scope's refusal
    /// is the grant's: a `drive.readonly` token that Drive refuses for one file is that file's
    /// permission, not the grant.
    pub async fn note_refusal(&self, scope: DriveReadScope, error: &DriveError) {
        let is_scope_missing = matches!(error, DriveError::SignInAgain);
        if !is_scope_missing || scope != DriveReadScope::ArchiveFiles {
            return;
        }
        // The refusal reply goes out either way; an unread grant only skips the Settings state.
        if let Ok(grant) = read_grant(&self.secrets).await {
            let lost = auth_lost(AuthProblem::MissingScope);
            record(self.media.as_ref(), grant.account.as_deref(), lost).await;
        }
    }

    /// The Drive client of `scope`, made with a new token the first time. Two first requests at
    /// once may each ask a token; the later client is kept, and both work.
    pub async fn reader(&self, scope: DriveReadScope) -> Result<Arc<DriveReader>, ReadRefusal> {
        if let Some(client) = self.cached(scope) {
            return Ok(client);
        }
        let tokens = Arc::new(GrantTokens {
            secrets: Arc::clone(&self.secrets),
            media: Arc::clone(&self.media),
            scope,
        });
        let access_token = tokens.token().await?;
        let client = DriveReader::for_reading(access_token, tokens).map_err(|_error| {
            ReadRefusal::Failed {
                cause: "drive_stream.client_setup",
                reply: ApiError::new(ErrorCode::Internal, "The Drive client could not be set up."),
            }
        })?;
        let client = Arc::new(client);
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(scope, Arc::clone(&client));
        Ok(client)
    }

    fn cached(&self, scope: DriveReadScope) -> Option<Arc<DriveReader>> {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&scope)
            .cloned()
    }
}
