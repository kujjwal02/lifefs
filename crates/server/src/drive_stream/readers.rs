//! The Drive clients the stream route reads with, one per account and token scope, and the
//! stream access Settings shows. Each token is narrowed to the files it must read: `drive.file`
//! for the archive lifefs uploaded, `drive.readonly` only for meeting-capture's uploads, which
//! `drive.file` cannot open. The archive step's own token (`POST /google/drive/token`) stays
//! `drive.file`.
//!
//! A client keeps its access token until Drive refuses it, then asks [`GrantTokens`] for a new
//! one once. So a seek costs no token request. The cache holds at most one client per account
//! and scope and replaces nothing: a refused token is renewed inside the client. Each
//! `drive.file` token request moves the account's Drive connection through the same writer as
//! the archive's token route, so a grant Google refuses shows in Settings.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use lifefs_core::AuthProblem;
use lifefs_google_accounts::uses::holds_scope;
use lifefs_google_accounts::{AccountsError, GoogleAccounts, GrantLookup};
use lifefs_media_archive::{AccessTokenSource, DriveError, DriveReader, TokenRenewal};
use lifefs_settings::SecretValue;
use lifefs_source_google_calendar::scopes::{DRIVE_FILE, DRIVE_READONLY};
use lifefs_source_google_calendar::{NarrowedAccessToken, OAuthClient};
use lifefs_source_sdk::SourceError;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::routes::drive_token::{TokenRefusal, auth_lost, record, recorded_token};
use crate::routes::google_routes::accounts_failure;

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
    pub(super) const fn url(self) -> &'static str {
        match self {
            Self::ArchiveFiles => DRIVE_FILE,
            Self::AnyFile => DRIVE_READONLY,
        }
    }
}

/// Whether any account with Drive playback on can stream meeting-capture's Drive uploads, from
/// the scopes its sign-in recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveStreamAccess {
    /// An account with Drive playback on holds `drive.readonly`.
    Granted,
    /// No account with Drive playback on holds `drive.readonly`: its grant predates the scope,
    /// or the owner unticked it. The owner signs that account in again.
    NeedsSignIn,
}

/// Why no Drive client could be made.
pub enum ReadRefusal {
    /// Only a new sign-in of the account fixes the grant.
    NeedsSignIn,
    /// The store, the OAuth client or Google's token endpoint failed. `cause` is
    /// the `error.kind` a log line names; `reply` says which to the caller.
    Failed {
        cause: &'static str,
        reply: ApiError,
    },
}

fn accounts_refusal(cause: &'static str) -> impl FnOnce(AccountsError) -> ReadRefusal {
    move |error| ReadRefusal::Failed {
        cause,
        reply: accounts_failure(error),
    }
}

/// The token requests of one account and scope.
struct GrantTokens {
    accounts: Arc<GoogleAccounts>,
    account: String,
    scope: DriveReadScope,
}

impl GrantTokens {
    /// A new access token narrowed to the scope. The token passes through memory only.
    async fn token(&self) -> Result<String, ReadRefusal> {
        let accounts = self.accounts.as_ref();
        let account = self.account.as_str();
        let scope = self.scope.url();
        let lookup = accounts
            .refresh_token_for(account, scope)
            .await
            .map_err(accounts_refusal("drive_stream.grant_unreadable"))?;
        let refresh_token = match lookup {
            GrantLookup::Token(refresh_token) => refresh_token,
            GrantLookup::Missing(problem) => {
                if self.scope == DriveReadScope::ArchiveFiles {
                    record(accounts, account, auth_lost(problem)).await;
                }
                return Err(ReadRefusal::NeedsSignIn);
            }
        };
        let client = accounts
            .oauth_client()
            .await
            .map_err(accounts_refusal("drive_stream.oauth_client"))?;
        // Only the archive scope's answer is the Drive connection's state, as in `note_refusal`.
        let token = match self.scope {
            DriveReadScope::ArchiveFiles => {
                recorded_token(accounts, account, &client, &refresh_token, scope).await
            }
            DriveReadScope::AnyFile => unrecorded_token(&client, &refresh_token, scope).await,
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

type ReaderKey = (String, DriveReadScope);

/// The stream route's Drive clients and the stream access state.
pub struct DriveReaders {
    accounts: Arc<GoogleAccounts>,
    clients: Mutex<HashMap<ReaderKey, Arc<DriveReader>>>,
}

impl DriveReaders {
    #[must_use]
    pub fn new(accounts: Arc<GoogleAccounts>) -> Self {
        Self {
            accounts,
            clients: Mutex::default(),
        }
    }

    /// Whether an account with Drive playback on holds `drive.readonly`, from the scopes its
    /// sign-in recorded. No Google request.
    pub async fn access(&self) -> Result<DriveStreamAccess, ReadRefusal> {
        let playback = self
            .accounts
            .playback_accounts()
            .await
            .map_err(accounts_refusal("drive_stream.scopes_unreadable"))?;
        let is_granted = playback
            .iter()
            .any(|account| holds_scope(account, DRIVE_READONLY));
        Ok(if is_granted {
            DriveStreamAccess::Granted
        } else {
            DriveStreamAccess::NeedsSignIn
        })
    }

    /// Records a Drive refusal that only a new sign-in fixes. Only the archive scope's refusal
    /// is the grant's: a `drive.readonly` token that Drive refuses for one file is that file's
    /// permission, not the grant.
    pub async fn note_refusal(&self, account: &str, scope: DriveReadScope, error: &DriveError) {
        let is_scope_missing = matches!(error, DriveError::SignInAgain);
        if !is_scope_missing || scope != DriveReadScope::ArchiveFiles {
            return;
        }
        let lost = auth_lost(AuthProblem::MissingScope);
        record(self.accounts.as_ref(), account, lost).await;
    }

    /// The Drive client of `account` and `scope`, made with a new token the first time. Two
    /// first requests at once may each ask a token; the later client is kept, and both work.
    pub async fn reader(
        &self,
        account: &str,
        scope: DriveReadScope,
    ) -> Result<Arc<DriveReader>, ReadRefusal> {
        let key = (account.to_owned(), scope);
        if let Some(client) = self.cached(&key) {
            return Ok(client);
        }
        let tokens = Arc::new(GrantTokens {
            accounts: Arc::clone(&self.accounts),
            account: account.to_owned(),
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
            .insert(key, Arc::clone(&client));
        Ok(client)
    }

    /// Drops the Drive clients of `account`, so no cached access token outlives its use.
    pub fn forget_account(&self, account: &str) {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(cached, _scope), _client| !cached.eq_ignore_ascii_case(account));
    }

    /// Drops every Drive client, as an OAuth client change does.
    pub fn forget_all(&self) {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn cached(&self, key: &ReaderKey) -> Option<Arc<DriveReader>> {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }
}
