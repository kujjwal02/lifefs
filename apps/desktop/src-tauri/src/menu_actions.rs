//! What each menu bar item does when clicked. The menu (`tray`) only draws `TrayState` and hands
//! the clicked `TrayAction` here, so the modules an item drives never import the menu back.
//! Each action runs in a span named for it, so its log lines say which item started them.

use tauri::AppHandle;
use tracing::{Instrument as _, Span};

use crate::tray::model::TrayAction;
use crate::tray::{self, Rebuild};
use crate::windows::{self, MainTarget, SettingsPane};
use crate::{call_stop, pause_menu, server_watch, updater, uploads};

/// Runs `action`. Server and outbox work goes to the async runtime: this runs on the main thread,
/// which a menu rebuild waits for.
pub fn run(app: &AppHandle, action: TrayAction) {
    let span = span_of(&action);
    let _entered = span.enter();
    match action {
        TrayAction::StopCall(target) => spawn(app, span.clone(), move |app| async move {
            if call_stop::stop(&app, &target).await == call_stop::Stopped::Ended {
                tray::update(&app, Rebuild::WhenChanged, |state| {
                    state.mark_stopped(target.call_id.clone());
                });
            }
            server_watch::refresh(&app).await;
        }),
        TrayAction::Reconnect => spawn(app, span.clone(), move |app| async move {
            server_watch::reconnect(&app).await;
        }),
        TrayAction::RetryUploads => spawn(app, span.clone(), move |app| async move {
            if uploads::requeue_rejected(&app).await.is_none() {
                crate::log::warn(
                    "outbox.requeue_failed",
                    "the rejected uploads could not be queued again",
                );
            }
            server_watch::refresh(&app).await;
        }),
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
        TrayAction::OpenSourceSettings => windows::open_settings(app, SettingsPane::Sources),
        TrayAction::OpenPermissionSettings => {
            windows::open_settings(app, SettingsPane::Permissions);
        }
        TrayAction::SwitchAll(to) => spawn(app, span.clone(), move |app| async move {
            pause_menu::switch_all(&app, to).await;
        }),
        TrayAction::OpenSettings => windows::open_settings(app, SettingsPane::General),
        TrayAction::OpenInspector => windows::open_inspector(app, None),
        TrayAction::InstallUpdate => updater::install_from_menu(app),
        TrayAction::Quit => app.exit(0),
    }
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
        TrayAction::Reconnect => tracing::info_span!("tray.reconnect"),
        TrayAction::RetryUploads => tracing::info_span!("tray.retry_uploads"),
        TrayAction::OpenMain => tracing::info_span!("tray.open_main"),
        TrayAction::OpenMeeting(_) => tracing::info_span!("tray.open_meeting"),
        TrayAction::OpenNotesFolder => tracing::info_span!("tray.open_notes_folder"),
        TrayAction::SwitchSource { .. } => tracing::info_span!("tray.switch_source"),
        TrayAction::OpenSourceSettings => tracing::info_span!("tray.open_source_settings"),
        TrayAction::OpenPermissionSettings => tracing::info_span!("tray.open_permission_settings"),
        TrayAction::SwitchAll(_) => tracing::info_span!("tray.switch_all"),
        TrayAction::OpenSettings => tracing::info_span!("tray.open_settings"),
        TrayAction::OpenInspector => tracing::info_span!("tray.open_inspector"),
        TrayAction::InstallUpdate => tracing::info_span!("tray.install_update"),
        TrayAction::Quit => tracing::info_span!("tray.quit"),
    }
}
