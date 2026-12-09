//! The menu's reads beside the server poll's notes and sources: the Google accounts and the Drive
//! copy, the jobs that wait for a retry, this Mac's archive steps, the Chrome extension's state,
//! and the permissions a call needs. Each read replaces the last; a failed server read keeps the
//! rows of the last answer, since the status row already says the server is not answering.

use std::sync::Arc;

use lifefs_permissions::PermissionState;
use tauri::{AppHandle, Manager as _};

use super::model::{
    ArchiveTally, CalendarAccount, CallAudioHere, DriveCopy, DriveRow, ExtensionShown, Feed,
    KeeperGrant, PermissionAnswers, ReadFailure, WaitingJobRow,
};
use super::{Rebuild, update};
use crate::capture::CaptureDriver;
use crate::permission_rows::{self, PermissionAnswer, PermissionKind, PermissionRow};
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{
    ConnectionStatus, DriveCopyView, GoogleAccountsView, JobView, UseHealthView,
};
use crate::setup_facts::extension_status;

/// The server's default page. A meeting whose waiting job falls past it shows no next try.
const WAITING_JOB_LIMIT: u16 = 200;

/// Reads everything but the permissions once and redraws the menu. The server poll calls this
/// every 10 s.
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

/// Reads the permissions a call needs and redraws their rows. Reading starts a short-lived copy
/// of the capture helper, so the server poll calls this once a minute.
pub async fn show_permissions(app: &AppHandle) {
    let answers = match permission_rows::read_rows(app).await {
        Ok(rows) => PermissionAnswers {
            microphone: answer_of(&rows, PermissionKind::Microphone),
            system_audio: answer_of(&rows, PermissionKind::SystemAudio),
            screen_recording: answer_of(&rows, PermissionKind::ScreenRecording),
            accessibility: answer_of(&rows, PermissionKind::Accessibility),
        },
        // `read_rows` says why in its error; a refusal is not guessed from a failed read.
        Err(_) => PermissionAnswers::UNREAD,
    };
    // Capture starts once, before the first poll, so a missing driver means call audio is off
    // for this run.
    let call_audio = if app.try_state::<Arc<CaptureDriver>>().is_some() {
        CallAudioHere::Records
    } else {
        CallAudioHere::Off
    };
    update(app, Rebuild::WhenChanged, |state| {
        state.permissions = answers;
        state.call_audio = call_audio;
    });
}

fn answer_of(rows: &[PermissionRow], permission: PermissionKind) -> PermissionState {
    match permission_rows::answer_in(rows, permission) {
        PermissionAnswer::Granted => PermissionState::Granted,
        PermissionAnswer::Denied => PermissionState::Denied,
        PermissionAnswer::NotDetermined => PermissionState::NotDetermined,
        PermissionAnswer::Unknown => PermissionState::Unknown,
    }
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
