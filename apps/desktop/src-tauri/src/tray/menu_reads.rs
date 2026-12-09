//! The menu's rows beside the server poll's notes and sources: the Google accounts, the Drive
//! copy and the jobs that wait for a retry, from the same tray summary, then this Mac's archive
//! steps, the Chrome extension's state, and the permissions a call needs, read here. Each read
//! replaces the last; a failed summary keeps the waiting jobs and the Drive row of the last
//! answer, since the status row already says the server is not answering. A failed part keeps
//! its own rows of the last answer the same way. The
//! permissions are read apart from the server poll: when the menu opens, when the main window
//! gains focus, after a call meets a refused permission, and every 10 min.

use std::time::Duration;

use tauri::{AppHandle, Manager as _};
use tokio::sync::Notify;

use super::model::{
    ArchiveTally, CalendarAccount, CallAudioHere, DriveCopy, DriveRow, ExtensionShown, Feed,
    KeeperGrant, PermissionAnswers, ReadFailure, WaitingJobRow,
};
use super::{Rebuild, update};
use crate::permission_rows::{self, PermissionKind};
use crate::server::ServerMenuRows;
use crate::server_replies::{ConnectionStatus, DriveCopyView, UseHealthView};
use crate::setup_facts::extension_status;

/// A permission changed in System Settings with no menu open and no window focused shows in the
/// menu bar icon this long after, at most.
const PERMISSION_READ_EVERY: Duration = Duration::from_mins(10);

/// Shows the summary's Google and waiting-job rows, reads the local rows but the permissions,
/// and redraws the menu. The server poll calls this at the `server_pace` interval. The server
/// lists at most 200 waiting jobs, so a meeting whose waiting job falls past them shows no next
/// try.
pub fn refresh(app: &AppHandle, server_rows: Result<&ServerMenuRows, ReadFailure>) {
    let archive = archive_tally(app);
    let extension = extension_status::read_status(app)
        .map_or(ExtensionShown::Unread, |status| ExtensionShown::of(&status));
    update(app, Rebuild::WhenChanged, |state| {
        match server_rows {
            Ok(rows) => {
                state.calendar_accounts = Feed::of_part(&rows.google, |google| {
                    google.accounts.iter().map(CalendarAccount::of).collect()
                });
                // A failed part keeps the Drive row and the waiting jobs of the last answer, as a
                // failed summary does: the calendar accounts row already says the part failed.
                if let Ok(google) = &rows.google {
                    state.drive = DriveRow::of(&drive_copy_of(&google.drive_copy), archive);
                }
                if let Ok(waiting) = &rows.waiting_retry_jobs {
                    state.show_waiting_jobs(waiting.iter().map(WaitingJobRow::of).collect());
                }
            }
            Err(failure) => state.calendar_accounts = Feed::Failed(failure),
        }
        state.extension = extension;
    });
}

/// The wake for a permission read now. Managed state, so the menu, the main window and the
/// capture notices reach the one reading loop.
#[derive(Debug, Default)]
pub struct PermissionReads {
    wake: Notify,
}

/// Asks the permission loop to read now. Wakes that land during a read are kept as one, so a menu
/// open and a window focus together cost one read.
pub fn read_permissions_soon(app: &AppHandle) {
    if let Some(reads) = app.try_state::<PermissionReads>() {
        reads.wake.notify_one();
    }
}

/// Reads the permission rows at start, then each `PERMISSION_READ_EVERY` or when woken, until the
/// app quits.
pub async fn run_permission_reads(app: AppHandle) {
    loop {
        show_permissions(&app).await;
        let reads = app.state::<PermissionReads>();
        tokio::select! {
            () = tokio::time::sleep(PERMISSION_READ_EVERY) => {}
            () = reads.wake.notified() => {}
        }
    }
}

/// Reads the permissions a call needs and redraws their rows.
///
/// Each read starts a short-lived copy of the app (`lifefs_permissions::read_records_with`). The
/// copy is needed: macOS keeps a process's first privacy answer for its whole life, so this
/// long-running process would never see a grant or a refusal made in System Settings after it
/// asked. A fresh process gets the current answer, and macOS attributes it to the app. The spawn
/// costs about 0.1 s of CPU, so it runs when the owner may have changed an answer, not on the
/// server poll.
async fn show_permissions(app: &AppHandle) {
    let answers = match permission_rows::read_rows(app).await {
        Ok(rows) => PermissionAnswers {
            microphone: permission_rows::answer_in(&rows, PermissionKind::Microphone),
            system_audio: permission_rows::answer_in(&rows, PermissionKind::SystemAudio),
            screen_recording: permission_rows::answer_in(&rows, PermissionKind::ScreenRecording),
            accessibility: permission_rows::answer_in(&rows, PermissionKind::Accessibility),
        },
        // `read_rows` says why in its error; a refusal is not guessed from a failed read.
        Err(_) => PermissionAnswers::UNREAD,
    };
    let call_audio = CallAudioHere::of_run(app);
    update(app, Rebuild::WhenChanged, |state| {
        state.permissions = answers;
        state.call_audio = call_audio;
    });
}

/// This Mac's archive steps, counted. `None` when the job queue did not read.
fn archive_tally(app: &AppHandle) -> Option<ArchiveTally> {
    match crate::call_jobs::listed_jobs(app) {
        Ok(jobs) => Some(ArchiveTally::of(jobs.into_iter().map(|job| job.state))),
        Err(error) => {
            crate::log::debug(error.kind(), "the call jobs did not read for the Drive row");
            None
        }
    }
}

fn drive_copy_of(view: &DriveCopyView) -> DriveCopy {
    match view {
        DriveCopyView::Off => DriveCopy::Off,
        DriveCopyView::On { drive, keeper } => DriveCopy::On {
            keeper: keeper.clone(),
            grant: match drive {
                UseHealthView::NeedsSignIn { .. }
                | UseHealthView::Connection {
                    status: ConnectionStatus::NeedsAuth { .. },
                    ..
                } => KeeperGrant::NeedsSignIn,
                UseHealthView::Off
                | UseHealthView::NotChecked
                | UseHealthView::Connection {
                    status:
                        ConnectionStatus::Healthy { .. }
                        | ConnectionStatus::Degraded { .. }
                        | ConnectionStatus::Paused { .. },
                    ..
                } => KeeperGrant::Usable,
            },
        },
    }
}
