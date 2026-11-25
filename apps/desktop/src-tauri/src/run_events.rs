//! The app's run loop events: what a quit, a restart and the app's last moment do.

use std::sync::Arc;

use tauri::{Manager as _, RunEvent};

use crate::windows::main_draft::{self, Leave, LeaveAnswer};
use crate::{capture, jobs, server_keeper, updater};

pub fn on_run_event(app: &tauri::AppHandle, event: RunEvent) {
    match event {
        // Closing the last window must not quit a menu bar app; only Quit does.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        // Quit. An unsaved draft in the main window asks first, and Discard quits again. Then
        // the app stays open while the captures stop, and the quit thread asks to exit again
        // when they have. Tauri cannot hold a restart, so its stops run in `Exit`; the updater
        // restarts only when no call is live.
        RunEvent::ExitRequested {
            code: Some(code),
            api,
            ..
        } if code != tauri::RESTART_EXIT_CODE => {
            match main_draft::on_leave(app, Leave::Quit { code }) {
                LeaveAnswer::Asking => {
                    api.prevent_exit();
                    return;
                }
                LeaveAnswer::GoOn => {}
            }
            if let Some(driver) = app.try_state::<Arc<capture::CaptureDriver>>() {
                let exit_app = app.clone();
                match driver.begin_quit(move || exit_app.exit(code)) {
                    capture::QuitProgress::Stopping => api.prevent_exit(),
                    capture::QuitProgress::Done => {}
                }
            }
        }
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => crate::media_links::open_all(app, &urls),
        #[cfg(target_os = "macos")]
        RunEvent::Ready => crate::media_links::on_ready(app),
        RunEvent::Exit => {
            // A helper, a job host or the app's own server must not outlive the app. The quit
            // stopped the captures already, unless the exit came another way.
            if let Some(driver) = app.try_state::<Arc<capture::CaptureDriver>>() {
                driver.stop_all();
            }
            if let Some(job_host) = app.try_state::<jobs::JobHostProcess>() {
                job_host.close();
            }
            // Last, so the captures and the job host stop before the server they send to.
            if let Some(server) = app.try_state::<server_keeper::ServerProcess>() {
                server.close();
            }
            updater::install_at_quit(app);
        }
        // Every other run event (window events, resume, the main loop's turns) needs nothing.
        _ => {}
    }
}
