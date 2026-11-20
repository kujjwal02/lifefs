//! The server's live calls, read in one place. The menu's call row and the capture driver both
//! follow this read, so the app sends one `GET /calls/live` per 10 s, not one each. It runs apart
//! from the menu's other reads in `server_watch`, which run in sequence, so a slow notes read
//! never delays the capture's view of a call the server ended.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tauri::{AppHandle, Manager as _};
use tokio::sync::watch;

use crate::DesktopState;
use crate::call_stop::StopTarget;
use crate::server::ServerError;
use crate::server_replies::{CallStatus, CallView};
use crate::server_watch::read_failure;
use crate::tray::model::{CallNow, CallPhase, Feed, LiveCallRow};
use crate::tray::{self, Rebuild};

/// A server end reaches the capture and the menu this long after it, at most.
const READ_EVERY: Duration = Duration::from_secs(10);

/// The newest read of the live calls.
#[derive(Debug)]
pub enum LiveCallsRead {
    /// No read has finished since the app started.
    NotRead,
    Read {
        /// When the read was sent: the capture compares it with its own session starts.
        at: Timestamp,
        calls: Result<Vec<CallView>, ServerError>,
    },
}

/// Holds the newest read for every follower. Managed state, so the readers and the loop share it.
#[derive(Debug)]
pub struct LiveCalls(watch::Sender<Arc<LiveCallsRead>>);

impl Default for LiveCalls {
    fn default() -> Self {
        Self(watch::Sender::new(Arc::new(LiveCallsRead::NotRead)))
    }
}

impl LiveCalls {
    /// A receiver that sees each read from now on.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Arc<LiveCallsRead>> {
        self.0.subscribe()
    }
}

/// Reads every 10 s until the app quits.
pub async fn run(app: AppHandle) {
    loop {
        read_now(&app).await;
        tokio::time::sleep(READ_EVERY).await;
    }
}

/// Reads the live calls once, hands the read to every follower and redraws the menu's call row.
/// A menu action that stops a call reads at once, so the capture hears the end too.
pub async fn read_now(app: &AppHandle) {
    let at = Timestamp::now();
    let calls = app.state::<DesktopState>().server().live_calls().await;
    let menu_call = match &calls {
        Ok(calls) => Feed::Read(CallNow::of(
            calls.iter().cloned().filter_map(live_call_row).collect(),
        )),
        Err(error) => Feed::Failed(read_failure(error)),
    };
    app.state::<LiveCalls>()
        .0
        .send_replace(Arc::new(LiveCallsRead::Read { at, calls }));
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_calls(menu_call);
    });
}

/// `None` for an ended call: the live list holds none, so one there is a server fault.
fn live_call_row(call: CallView) -> Option<LiveCallRow> {
    let phase = match call.status {
        CallStatus::Detected { .. } => CallPhase::Detected,
        CallStatus::Recording { .. } => CallPhase::Recording,
        CallStatus::Paused { .. } => CallPhase::Paused,
        CallStatus::Ended { .. } => {
            crate::log::warn(
                "tray.live_call_ended",
                "the server listed an ended call among the live calls",
            );
            return None;
        }
    };
    Some(LiveCallRow {
        phase,
        title: call.title,
        started_at: call.started_at,
        stop: StopTarget {
            call_id: call.id,
            source: call.source,
            session_ids: call.session_ids,
        },
    })
}
