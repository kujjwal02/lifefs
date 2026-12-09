//! The menu's Resume of a call it stopped, as meeting-capture's tray offered it
//! (`crates/app/src/tray.rs:228-247` at 9ea7e3a): the source that holds the stopped session
//! records again, and the capture follows it. A huddle resumes in the reader at once. A Meet
//! session resumes through the host and the extension, by the popup's Resume rules: within
//! 5 minutes of the Stop the session goes on, later the tab starts a new one. What was said
//! between the Stop and the Resume press stays on the Mac (decision 104): the huddle cursor and
//! the host's gate refuse it, also from a tab that never heard the Stop.
//!
//! Resume is offered while the source still holds the stopped session, as meeting-capture
//! offered it while the stopped call lasted: the huddle is open, or the Meet tab's session has
//! not ended.

use std::sync::Arc;

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_native_host::carries_content;
use tauri::{AppHandle, Manager as _};

use super::owed_stops::{self, MenuStop};
use super::server_stop::{ServerStop, StopEvent};
use crate::huddle::{HuddleControl, HuddleResume};
use crate::outbox_drain::on_outbox;
use crate::tray::{self, Rebuild};
use crate::uploads::SharedOutbox;

/// One press of a Resume row: the menu Stop it resumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumePress {
    pub stop: MenuStop,
}

/// Whether the source took the Resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MacResume {
    Resumed,
    /// The outbox did not take the request, or the reader no longer holds the Stop; the log
    /// names which.
    NotResumed,
}

/// Resumes the stopped sessions of `press`. An owed Stop is dropped first, under the delivery
/// lock, so the server never ends the resumed call at the old Stop. The menu row goes once the
/// source took the Resume, and stays for another press when it did not.
pub async fn resume(app: &AppHandle, press: ResumePress) {
    let resumed_at = Timestamp::now();
    let stop = press.stop;
    if owed_stops::resume(app, &stop.key).await.is_none() {
        owed_stops::log_step(
            stop.server,
            StopEvent::ResumePressed,
            stop.server.step(StopEvent::ResumePressed),
        );
    }
    let resumed = relay_resume(app, &stop, resumed_at).await;
    tray::update(app, Rebuild::WhenChanged, |state| match resumed {
        MacResume::Resumed => state.forget_stop(&stop.key),
        MacResume::NotResumed => state.show_stop(MenuStop {
            server: ServerStop::Resumed,
            ..stop.clone()
        }),
    });
    match resumed {
        MacResume::Resumed => tracing::info!("a menu Resume restarted a call's capture"),
        MacResume::NotResumed => {}
    }
    crate::server_watch::read_soon(app);
}

/// Tells each stopped session of `stop` to record again.
async fn relay_resume(app: &AppHandle, stop: &MenuStop, resumed_at: Timestamp) -> MacResume {
    match stop.source {
        SourceKind::Meet => {
            let Some(shared) = app.try_state::<SharedOutbox>() else {
                crate::log::warn(
                    "resume.outbox_missing",
                    "the Meet call was not resumed: the outbox did not open",
                );
                return MacResume::NotResumed;
            };
            let session_ids = stop.session_ids.clone();
            let stopped_at = stop.pressed_at;
            let written = on_outbox(&shared.outbox, move |outbox| {
                for session_id in &session_ids {
                    outbox.request_resume(session_id, stopped_at, resumed_at, carries_content)?;
                }
                Ok(())
            })
            .await;
            if written.is_none() {
                crate::log::warn(
                    "resume.request_failed",
                    "the Meet call was not resumed: the outbox did not take the request",
                );
                return MacResume::NotResumed;
            }
            MacResume::Resumed
        }
        SourceKind::SlackHuddle => {
            let Some(control) = app.try_state::<Arc<HuddleControl>>() else {
                crate::log::warn(
                    "resume.huddle_reader_missing",
                    "the huddle was not resumed: the huddle reader is not running",
                );
                return MacResume::NotResumed;
            };
            let mut resumed = MacResume::NotResumed;
            for session_id in &stop.session_ids {
                match control.resume(session_id, resumed_at) {
                    HuddleResume::Resumed => resumed = MacResume::Resumed,
                    HuddleResume::NotStopped => {}
                }
            }
            if resumed == MacResume::NotResumed {
                crate::log::warn(
                    "resume.huddle_not_stopped",
                    "the huddle was not resumed: the reader no longer holds its Stop",
                );
            }
            resumed
        }
        // Nothing on this Mac captures these, so the menu offers no Resume for them.
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            MacResume::NotResumed
        }
    }
}
