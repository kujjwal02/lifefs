//! What each menu bar item does when clicked. The menu (`tray`) only draws `TrayState` and hands
//! the clicked `TrayAction` here, so the modules an item drives never import the menu back.
//! Each action runs in a span named for it, so its log lines say which item started them.

use tauri::{AppHandle, Manager as _};
use tracing::{Instrument as _, Span};

use crate::server::ServerClient;
use crate::tray;
use crate::tray::model::TrayAction;
use crate::windows::{self, MainTarget, SettingsPane};
use crate::{
    DesktopState, call_stop, edit_overwrite, job_retry, logs_folder, pause_menu, server_watch,
    updater, uploads,
};

/// Runs `action`. Server and outbox work goes to the async runtime: this runs on the main thread,
/// which a menu rebuild waits for.
pub fn run(app: &AppHandle, action: TrayAction) {
    let span = span_of(&action);
    let _entered = span.enter();
    match action {
        TrayAction::StopCall(press) => {
            spawn(app, span.clone(), move |app| async move {
                call_stop::stop(&app, press).await;
                server_watch::refresh(&app).await;
            });
        }
        TrayAction::ResumeCall(press) => {
            spawn(app, span.clone(), move |app| async move {
                call_stop::resume(&app, press).await;
                server_watch::refresh(&app).await;
            });
        }
        TrayAction::Reconnect => spawn(app, span.clone(), move |app| async move {
            server_watch::reconnect(&app).await;
        }),
        TrayAction::RetryUploads => spawn(app, span.clone(), retry_uploads),
        TrayAction::RetryFailedJobs => spawn(app, span.clone(), move |app| async move {
            job_retry::retry_failed(&app).await;
        }),
        TrayAction::RetryJob { job_id } => retry_job(app, span.clone(), job_id),
        TrayAction::OverwriteEdits {
            meeting_id,
            meeting_title,
        } => edit_overwrite::confirm(app, span.clone(), meeting_id, &meeting_title),
        TrayAction::OpenMain => windows::open_main(app, MainTarget::Today),
        TrayAction::OpenMeeting(meeting_id) => windows::open_main(
            app,
            MainTarget::Meeting {
                meeting_id,
                at_ms: 0,
            },
        ),
        TrayAction::OpenNotesFolder => spawn(app, span.clone(), move |app| async move {
            tray::open_notes_folder(&app).await;
        }),
        TrayAction::SwitchSource { source, to } => {
            spawn(app, span.clone(), move |app| async move {
                pause_menu::switch_source(&app, source, to).await;
            });
        }
        TrayAction::OpenSettingsAt(place) => windows::open_settings(app, place),
        TrayAction::SwitchAll(to) => spawn(app, span.clone(), move |app| async move {
            pause_menu::switch_all(&app, to).await;
        }),
        TrayAction::OpenSettings => windows::open_settings(app, SettingsPane::General),
        TrayAction::OpenInspector => windows::open_inspector(app, None),
        TrayAction::ShowLogFile => logs_folder::reveal_newest_log(app),
        TrayAction::CheckForUpdates => spawn(app, span.clone(), move |app| async move {
            updater::check_from_menu(&app).await;
        }),
        TrayAction::InstallUpdate => updater::install_from_menu(app),
        TrayAction::Quit => app.exit(0),
    }
}

/// Queues the uploads the server refused again, then reads the server state.
async fn retry_uploads(app: AppHandle) {
    if uploads::requeue_rejected(&app).await.is_none() {
        crate::log::warn(
            "outbox.requeue_failed",
            "the rejected uploads could not be queued again",
        );
    }
    server_watch::refresh(&app).await;
}

/// Retries one failed job through `POST /jobs/{id}/retry`, then reads the jobs and the notes
/// again, so the meeting's submenu loses its failure. A job another client retried meanwhile
/// answers 409, and the next read shows it running.
fn retry_job(app: &AppHandle, span: Span, job_id: i64) {
    spawn(app, span, move |app| async move {
        retry_one_job(&app, job_id).await;
    });
}

async fn retry_one_job(app: &AppHandle, job_id: i64) {
    let server = app.state::<DesktopState>().server();
    let path = format!("/jobs/{job_id}/retry");
    let retried = match server.request(reqwest::Method::POST, &path) {
        Ok(request) => ServerClient::send(request).await.map(drop),
        Err(error) => Err(error),
    };
    if let Err(error) = retried {
        crate::log::warn(error.kind(), "a failed job was not retried");
    }
    job_retry::show_failed(app, &server).await;
    server_watch::refresh(app).await;
}

fn spawn<Work>(app: &AppHandle, span: Span, work: impl FnOnce(AppHandle) -> Work)
where
    Work: Future<Output = ()> + Send + 'static,
{
    tauri::async_runtime::spawn(work(app.clone()).instrument(span));
}

#[allow(
    clippy::cognitive_complexity,
    reason = "each arm is one `info_span!`, whose expansion clippy counts as branches"
)]
fn span_of(action: &TrayAction) -> Span {
    match action {
        TrayAction::StopCall(_) => tracing::info_span!("tray.stop_call"),
        TrayAction::ResumeCall(_) => tracing::info_span!("tray.resume_call"),
        TrayAction::Reconnect => tracing::info_span!("tray.reconnect"),
        TrayAction::RetryUploads => tracing::info_span!("tray.retry_uploads"),
        TrayAction::RetryFailedJobs => tracing::info_span!("tray.retry_failed_jobs"),
        TrayAction::RetryJob { .. } => tracing::info_span!("tray.retry_job"),
        TrayAction::OverwriteEdits { .. } => tracing::info_span!("tray.overwrite_edits"),
        TrayAction::OpenMain => tracing::info_span!("tray.open_main"),
        TrayAction::OpenMeeting(_) => tracing::info_span!("tray.open_meeting"),
        TrayAction::OpenNotesFolder => tracing::info_span!("tray.open_notes_folder"),
        TrayAction::SwitchSource { .. } => tracing::info_span!("tray.switch_source"),
        TrayAction::OpenSettingsAt(_) => tracing::info_span!("tray.open_settings_pane"),
        TrayAction::SwitchAll(_) => tracing::info_span!("tray.switch_all"),
        TrayAction::OpenSettings => tracing::info_span!("tray.open_settings"),
        TrayAction::OpenInspector => tracing::info_span!("tray.open_inspector"),
        TrayAction::ShowLogFile => tracing::info_span!("tray.show_log_file"),
        TrayAction::CheckForUpdates => tracing::info_span!("tray.check_for_updates"),
        TrayAction::InstallUpdate => tracing::info_span!("tray.install_update"),
        TrayAction::Quit => tracing::info_span!("tray.quit"),
    }
}
