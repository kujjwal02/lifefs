//! Which account reads a meeting file at ticket issue. The accounts with Drive playback on are
//! tried in match order, the account that keeps recordings first for an archived copy, until
//! one's Drive gives the file. A faulted account is skipped. When none does, the reply names each account's failure; it names
//! only stored accounts, never an owner the file's Drive metadata reports.

use lifefs_core::{DriveFileId, RecordingsKeeper};
use lifefs_media_archive::{DriveError, DriveReader, RequestedRange};
use serde::Serialize;
use utoipa::ToSchema;

use super::DriveReadScope;
use super::locate::DriveCopy;
use super::readers::{DriveReaders, ReadRefusal};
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
        account: String,
        file_id: DriveFileId,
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
pub async fn probe(app: &AppState, copy: &DriveCopy) -> Result<Probe, ApiError> {
    let scope = copy.scope();
    let readers = &app.drive_stream.readers;
    let mut failures = Vec::new();
    let mut first_fault = None;
    for account in candidates(app, scope).await? {
        match try_account(readers, &account, copy).await {
            Ok(file_id) => return Ok(Probe::Readable { account, file_id }),
            Err(AccountAnswer::Unreadable(failure)) => {
                failures.push(AccountStreamFailure { account, failure });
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

/// The accounts with Drive playback on, in match order. The keeper uploaded the archive, so it
/// goes first for an archived copy.
async fn candidates(app: &AppState, scope: DriveReadScope) -> Result<Vec<String>, ApiError> {
    let accounts = app.google.as_ref();
    let mut playback: Vec<String> = accounts
        .playback_accounts()
        .await
        .map_err(accounts_failure)?
        .into_iter()
        .map(|account| account.email)
        .collect();
    match scope {
        DriveReadScope::ArchiveFiles => {
            let keeper = accounts
                .recordings_keeper()
                .await
                .map_err(accounts_failure)?;
            if let RecordingsKeeper::Account(keeper) = keeper
                && let Some(position) = playback.iter().position(|email| *email == keeper)
            {
                let keeper = playback.remove(position);
                playback.insert(0, keeper);
            }
        }
        DriveReadScope::AnyFile => {}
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

/// One account's answer: the file's Drive id, or why its Drive gave no bytes.
async fn try_account(
    readers: &DriveReaders,
    account: &str,
    copy: &DriveCopy,
) -> Result<DriveFileId, AccountAnswer> {
    let scope = copy.scope();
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
            readers.note_refusal(account, scope, &error).await;
            Err(match stream_failure(&error, scope) {
                Ok(failure) => AccountAnswer::Unreadable(failure),
                Err(fault) => AccountAnswer::Faulted(fault),
            })
        }
    }
}

/// The Drive id of the copy, once Drive has shown it gives the account its bytes. An imported
/// file costs a one-byte read; an archived one a folder walk that checks size and SHA-256.
async fn readable_file(reader: &DriveReader, copy: DriveCopy) -> Result<DriveFileId, DriveError> {
    match copy {
        DriveCopy::Imported(file_id) => {
            let first_byte = RequestedRange::From {
                first: 0,
                last: Some(0),
            };
            reader.media(&file_id, Some(first_byte)).await?;
            Ok(file_id)
        }
        DriveCopy::Archived { folder, file } => reader.archived_file(&folder, &file).await,
    }
}
