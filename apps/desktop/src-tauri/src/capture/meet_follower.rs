//! Where the menu reads the Meet sessions on this Mac for its Stop and Resume rows (decision
//! 118). The capture driver follows them as it drives call audio. With call audio off (no call
//! log key, no job queue, no helper binary) no driver runs, yet Meet captions still record, so a
//! reader of its own follows the same outbox lines for the menu alone. That reader takes no
//! server read, so another client's Stop shows there only through the server's own rows.

use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};

use super::meet_calls::{LiveMeetSession, MeetCalls};
use super::{CaptureDriver, ReconcilePace, reconcile_interval};

/// The Meet sessions' reader. Managed state.
pub enum MeetSessionReader {
    Driver(Arc<CaptureDriver>),
    MenuOnly(Arc<MenuMeetCalls>),
}

impl MeetSessionReader {
    /// The Meet sessions this Mac follows as of the last read.
    #[must_use]
    pub fn live_sessions(&self, now: Timestamp) -> Vec<LiveMeetSession> {
        match self {
            Self::Driver(driver) => driver.live_meet_sessions(now),
            Self::MenuOnly(calls) => calls
                .meet
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .live_sessions(now),
        }
    }
}

/// The Meet sessions read for the menu alone, while no capture driver runs.
pub struct MenuMeetCalls {
    outbox: Arc<Outbox>,
    meet: Mutex<MeetCalls>,
}

impl MenuMeetCalls {
    /// One read, and the pace for the next.
    fn read(&self, now: Timestamp) -> ReconcilePace {
        let mut meet = self.meet.lock().unwrap_or_else(PoisonError::into_inner);
        if meet.wishes(&self.outbox, now).is_err() {
            crate::log::warn(
                "capture.meet_lines_unread",
                "could not read the Meet lines, so the menu's Meet rows wait for the next read",
            );
        }
        // No call audio runs on this Mac, so a popup Stop has no audio to cut.
        meet.take_popup_stops();
        if meet.has_sessions() {
            ReconcilePace::CallLive
        } else {
            ReconcilePace::NoCall
        }
    }
}

/// Manages the driver as the menu's reader.
pub(super) fn follow_with_driver(app: &AppHandle, driver: &Arc<CaptureDriver>) {
    app.manage(MeetSessionReader::Driver(Arc::clone(driver)));
}

/// Reads the Meet lines for the menu at the driver's pace, until the app quits.
pub(super) fn follow_menu_only(app: &AppHandle, outbox: Arc<Outbox>) {
    let calls = Arc::new(MenuMeetCalls {
        outbox,
        meet: Mutex::new(MeetCalls::new()),
    });
    app.manage(MeetSessionReader::MenuOnly(Arc::clone(&calls)));
    tauri::async_runtime::spawn(async move {
        loop {
            let tick = Arc::clone(&calls);
            let pace = tauri::async_runtime::spawn_blocking(move || tick.read(Timestamp::now()))
                .await
                .unwrap_or_else(|_| {
                    crate::log::error(
                        "capture.meet_read_panicked",
                        "a read of the Meet lines for the menu panicked",
                    );
                    ReconcilePace::CallLive
                });
            tokio::time::sleep(reconcile_interval(pace)).await;
        }
    });
}
