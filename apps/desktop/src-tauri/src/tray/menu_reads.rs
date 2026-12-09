//! The menu's reads beside the server poll's notes and sources: the Google accounts and the Drive
//! copy, the jobs that wait for a retry, this Mac's archive steps, the Chrome extension's state,
//! and the permissions a call needs. Each read replaces the last; a failed server read keeps the
//! rows of the last answer, since the status row already says the server is not answering. The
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
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{
    ConnectionStatus, DriveCopyView, GoogleAccountsView, JobView, UseHealthView,
};
use crate::setup_facts::extension_status;

/// The server's default page. A meeting whose waiting job falls past it shows no next try.
const WAITING_JOB_LIMIT: u16 = 200;
/// A permission changed in System Settings with no menu open and no window focused shows in the
/// menu bar icon this long after, at most.
const PERMISSION_READ_EVERY: Duration = Duration::from_mins(10);

/// Reads everything but the permissions once and redraws the menu. The server poll calls this
/// at the `server_pace` interval.
pub async fn refresh(app: &AppHandle, server: &ServerClient) {
    let google = google_accounts(server).await;
    let waiting = waiting_jobs(server).await;
    let archive = archive_tally(app);
    let extension = extension_status::read_status(app)
        .map_or(ExtensionShown::Unread, |status| ExtensionShown::of(&status));
    update(app, Rebuild::WhenChanged, |state| {
        match google {
            Ok(google) => {
                state.calendar_accounts =
                    Feed::Read(google.accounts.iter().map(CalendarAccount::of).collect());
                state.drive = DriveRow::of(&drive_copy_of(&google.drive_copy), archive);
            }
            Err(failure) => state.calendar_accounts = Feed::Failed(failure),
        }
        if let Some(waiting) = waiting {
            state.show_waiting_jobs(waiting);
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

/// `GET /google/accounts`, with the Drive copy the Setup read leaves out.
async fn google_accounts(server: &ServerClient) -> Result<GoogleAccountsView, ReadFailure> {
    let read = async {
        let request = server.request(reqwest::Method::GET, "/google/accounts")?;
        ServerClient::send(request)
            .await?
            .json::<GoogleAccountsView>()
            .await
            .map_err(ServerError::Reply)
    };
    read.await.map_err(|error| {
        crate::log::debug(error.kind(), "the Google accounts did not load");
        ReadFailure::of(&error)
    })
}

/// `GET /jobs?state=waiting_retry`. `None` when the read failed.
async fn waiting_jobs(server: &ServerClient) -> Option<Vec<WaitingJobRow>> {
    let path = format!("/jobs?state=waiting_retry&limit={WAITING_JOB_LIMIT}");
    let read = async {
        let request = server.request(reqwest::Method::GET, &path)?;
        ServerClient::send(request)
            .await?
            .json::<Vec<JobView>>()
            .await
            .map_err(ServerError::Reply)
    };
    match read.await {
        Ok(jobs) => Some(jobs.iter().map(WaitingJobRow::of).collect()),
        Err(error) => {
            crate::log::debug(error.kind(), "the waiting jobs did not load");
            None
        }
    }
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
