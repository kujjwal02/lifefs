//! The owner's restore of a purged call from Drive (decision 95). The meeting page offers it
//! where it says the recording left this Mac. The files come back into the call folder by the
//! receipt the archive step left there, then a `media_restored` line tells the server, which
//! counts the retention again from the restore.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallFolderName, CallKey, CaptureEnd};
use lifefs_desktop_jobs::{ArchiveCheck, PurgeRefusal, RestoreRefusal};
use lifefs_device_token::DeviceTokenFile;
use lifefs_media_archive::ArchiveError;
use tauri::{AppHandle, Manager as _};

use super::report::enqueue_line;
use crate::DesktopState;
use crate::commands::CommandError;
use crate::uploads::SharedOutbox;

/// Puts a purged call's files back into `call_folder` from Drive, and reports the restore.
/// `media_at` is the record's capture end, RFC 3339, which joins the line to the record.
///
/// # Errors
///
/// A message for the owner: what stopped the restore and what to do.
#[tauri::command]
#[specta::specta]
// Tauri hands commands their arguments by value.
#[allow(clippy::needless_pass_by_value)]
pub async fn restore_call_media(
    app: AppHandle,
    call_folder: String,
    media_at: String,
) -> Result<(), CommandError> {
    let bad_request =
        || CommandError::new("The meeting page named a recording this Mac cannot read.");
    let call_folder = CallFolderName::parse(&call_folder).map_err(|_| bad_request())?;
    let media_at = media_at.parse::<Timestamp>().map_err(|_| bad_request())?;
    let call_key: CallKey = lifefs_capture_supervisor::call_key_of_folder(call_folder.as_str())
        .ok_or_else(bad_request)?;
    let state = app.state::<DesktopState>();
    let folder = state.dirs().call_media().join(call_folder.as_str());
    let server = state.server();
    let token_path = server
        .token_path()
        .ok_or_else(|| CommandError::new("This Mac holds no token folder for the server."))?;
    let archive = ArchiveCheck::new(
        server.base_url().as_str(),
        DeviceTokenFile::at(token_path.to_path_buf()),
    )
    .map_err(|_| CommandError::new("The server address in Settings is not a web address."))?;
    if let Err(refusal) = archive.restore(&folder).await {
        crate::log::warn(refusal.kind(), "a call's media was not restored from Drive");
        return Err(CommandError::new(refusal_text(&refusal)));
    }
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = "archived",
        "restored a call's media from Drive"
    );
    report_restored(&app, call_key, CaptureEnd::of_last_sample(media_at))
}

/// Queues the `media_restored` line. The files are back either way; a line that is not queued
/// leaves the server's record purged, so the owner is told to try again.
fn report_restored(
    app: &AppHandle,
    call_key: CallKey,
    media_at: CaptureEnd,
) -> Result<(), CommandError> {
    let not_reported = || {
        crate::log::warn(
            "media_restore.report_failed",
            "the media_restored line was not queued",
        );
        CommandError::new(
            "The files are back on this Mac, but the app could not tell the server. Restore \
             again to tell it.",
        )
    };
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        return Err(not_reported());
    };
    let line = CallAudioLine::MediaRestored {
        call_key,
        at: media_at,
        reported_at: Timestamp::now(),
    };
    if enqueue_line(&shared.outbox, &line) {
        Ok(())
    } else {
        Err(not_reported())
    }
}

fn refusal_text(refusal: &RestoreRefusal) -> &'static str {
    match refusal {
        RestoreRefusal::NoReceipt => {
            "This Mac holds no archive record for the call, so it cannot find the files on \
             Google Drive."
        }
        RestoreRefusal::Drive(refusal) => drive_text(refusal),
        RestoreRefusal::Archive(error) => archive_text(error),
        RestoreRefusal::Job(_) => "The call folder's archive record could not be read.",
    }
}

fn drive_text(refusal: &PurgeRefusal) -> &'static str {
    match refusal {
        PurgeRefusal::ArchiveOff => "The Google Drive archive is off. Turn it on, then restore.",
        PurgeRefusal::DriveNeedsConsent => {
            "Google Drive needs you to sign in again before the files can come back."
        }
        PurgeRefusal::Drive(error) => archive_text(error),
        PurgeRefusal::OtherDriveFolder | PurgeRefusal::JobNotDone | PurgeRefusal::Job(_) => {
            "The app could not get access to Google Drive. Try again in a minute."
        }
    }
}

fn archive_text(error: &ArchiveError) -> &'static str {
    match error {
        ArchiveError::Drive(_) => {
            "Google Drive did not give the files back. Try again in a minute."
        }
        ArchiveError::Busy => "The app is working on this call's files. Try again in a minute.",
        ArchiveError::LocalFileDiffers { .. } => {
            "A file with other content is in the call folder, so the restore left it as it is."
        }
        ArchiveError::VerificationFailed { .. } | ArchiveError::ReceiptIncomplete => {
            "Google Drive no longer holds the files as they were archived."
        }
        ArchiveError::LocalFile { .. } => "macOS refused to write the files into the call folder.",
        ArchiveError::PathOutsideFolder
        | ArchiveError::LocalMismatch { .. }
        | ArchiveError::NoCallMedia
        | ArchiveError::NotACallFolder => {
            "The call folder's archive record is not one this app can use."
        }
        ArchiveError::HolderUnknown => {
            "The Google account that holds this call's Drive copy is not known here."
        }
    }
}
