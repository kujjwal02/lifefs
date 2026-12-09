//! Which account reads a meeting file at ticket issue. The accounts with Drive playback on are
//! tried in match order until one's Drive gives the file. For an archived copy, the account the
//! archive step uploaded to goes first, else the keeper. A faulted account is skipped. When none
//! does, the reply names each account's failure; it names only stored accounts, never an owner
//! the file's Drive metadata reports.

use lifefs_core::{DriveCopy, DriveFileId, GoogleEmail};
use lifefs_media_archive::{DriveError, DriveReader, RequestedRange};
use serde::Serialize;
use utoipa::ToSchema;

use super::locate::DriveFileLocation;
use super::readers::{DriveReadScope, DriveReaders, ReadRefusal};
use super::ticket_routes::{DriveStreamFailure, refusal_reply, stream_failure};
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::routes::google_routes::accounts_failure;

/// Why one account's Drive gave no bytes of the file.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AccountStreamFailure {
    pub account: String,
    pub failure: DriveStreamFailure,
}

/// The account that read the file, or why every account failed.
pub enum Probe {
    Readable {
        account: GoogleEmail,
        file_id: DriveFileId,
        /// The token scope that read it, which the stream then reads with.
        scope: DriveReadScope,
    },
    Unreadable {
        /// The file's own state when an account could ask Drive; `needs_sign_in` when none
        /// could.
        failure: DriveStreamFailure,
        accounts: Vec<AccountStreamFailure>,
    },
}

/// Tries each account until one reads `copy`. An account whose Drive client or Drive faulted is
/// skipped, so one broken account never hides a file another account reads.
///
/// # Errors
/// The store failed, or every account faulted: no account's answer says anything about the
/// file then.
pub async fn probe(app: &AppState, copy: &DriveFileLocation) -> Result<Probe, ApiError> {
    let readers = &app.drive_stream.readers;
    let mut failures = Vec::new();
    let mut first_fault = None;
    for account in candidates(app, copy).await? {
        match try_account(readers, &account, copy).await {
            Ok((file_id, scope)) => {
                return Ok(Probe::Readable {
                    account,
                    file_id,
                    scope,
                });
            }
            Err(AccountAnswer::Unreadable(failure)) => {
                failures.push(AccountStreamFailure {
                    account: account.as_str().to_owned(),
                    failure,
                });
            }
            Err(AccountAnswer::Faulted(fault)) => {
                first_fault.get_or_insert(fault);
            }
        }
    }
    if failures.is_empty()
        && let Some(fault) = first_fault
    {
        return Err(fault);
    }
    let failure = failures
        .iter()
        .map(|tried| tried.failure)
        .find(|failure| *failure != DriveStreamFailure::NeedsSignIn)
        .unwrap_or(DriveStreamFailure::NeedsSignIn);
    Ok(Probe::Unreadable {
        failure,
        accounts: failures,
    })
}

/// The accounts with Drive playback on, in match order. For an archived copy, the account that
/// holds it goes first; for a copy whose account is unknown, the keeper, which uploaded every
/// copy before the store recorded the account.
async fn candidates(
    app: &AppState,
    copy: &DriveFileLocation,
) -> Result<Vec<GoogleEmail>, ApiError> {
    let accounts = app.google.as_ref();
    let mut playback: Vec<GoogleEmail> = accounts
        .playback_accounts()
        .await
        .map_err(accounts_failure)?
        .into_iter()
        .map(|account| account.email)
        .collect();
    let holder = match copy {
        DriveFileLocation::Imported(_) => None,
        DriveFileLocation::Archived {
            account: Some(account),
            ..
        } => Some(account.clone()),
        DriveFileLocation::Archived { account: None, .. } => {
            match accounts.drive_copy().await.map_err(accounts_failure)? {
                DriveCopy::On { keeper } => Some(keeper),
                DriveCopy::Off => None,
            }
        }
    };
    if let Some(holder) = holder
        && let Some(position) = playback.iter().position(|email| *email == holder)
    {
        let holder = playback.remove(position);
        playback.insert(0, holder);
    }
    Ok(playback)
}

/// Why one account gave no file id.
enum AccountAnswer {
    /// Drive answered about the file, or the account needs a sign-in.
    Unreadable(DriveStreamFailure),
    /// The token endpoint or Drive faulted: the answer says nothing about the file.
    Faulted(ApiError),
}

/// One account's answer: the file's Drive id and the scope that read it, or why its Drive gave
/// no bytes. Each of the copy's scopes is tried in turn while the account needs a sign-in for
/// the one before; any other answer is the account's.
async fn try_account(
    readers: &DriveReaders,
    account: &GoogleEmail,
    copy: &DriveFileLocation,
) -> Result<(DriveFileId, DriveReadScope), AccountAnswer> {
    for &scope in copy.read_scopes() {
        match try_scope(readers, account, copy, scope).await {
            Ok(file_id) => return Ok((file_id, scope)),
            Err(AccountAnswer::Unreadable(DriveStreamFailure::NeedsSignIn)) => {}
            Err(answer) => return Err(answer),
        }
    }
    Err(AccountAnswer::Unreadable(DriveStreamFailure::NeedsSignIn))
}

/// One account's answer with a token of `scope`.
async fn try_scope(
    readers: &DriveReaders,
    account: &GoogleEmail,
    copy: &DriveFileLocation,
    scope: DriveReadScope,
) -> Result<DriveFileId, AccountAnswer> {
    let reader = match readers.reader(account, scope).await {
        Ok(reader) => reader,
        Err(ReadRefusal::NeedsSignIn) => {
            return Err(AccountAnswer::Unreadable(DriveStreamFailure::NeedsSignIn));
        }
        Err(refusal @ ReadRefusal::Failed { .. }) => {
            return Err(AccountAnswer::Faulted(refusal_reply(refusal)));
        }
    };
    match readable_file(&reader, copy.clone()).await {
        Ok(file_id) => Ok(file_id),
        Err(error) => {
            readers.note_refusal(account.as_str(), scope, &error).await;
            Err(match stream_failure(&error, scope) {
                Ok(failure) => AccountAnswer::Unreadable(failure),
                Err(fault) => AccountAnswer::Faulted(fault),
            })
        }
    }
}

/// The Drive id of the copy, once Drive has shown it gives the account its bytes. An imported
/// file costs a one-byte read; an archived one a listing of the call's Drive folder that matches
/// the file by name, and an original by its size and SHA-256 too.
async fn readable_file(
    reader: &DriveReader,
    copy: DriveFileLocation,
) -> Result<DriveFileId, DriveError> {
    match copy {
        DriveFileLocation::Imported(file_id) => {
            let first_byte = RequestedRange::From {
                first: 0,
                last: Some(0),
            };
            reader.media(&file_id, Some(first_byte)).await?;
            Ok(file_id)
        }
        DriveFileLocation::Archived { folder, file, .. } => {
            reader.archived_file(&folder, &file).await
        }
    }
}
