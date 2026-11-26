//! The server's live calls, read in one place. The menu's call row and the capture driver both
//! follow this read, so the app sends one `GET /calls/live` per 10 s, not one each. It runs apart
//! from the menu's other reads in `server_watch`, which run in sequence, so a slow notes read
//! never delays the capture's view of a call the server ended. One task does every read, so reads
//! never overlap and an older read can never land after a newer one.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{Notify, watch};

use crate::DesktopState;
use crate::call_stop::StopTarget;
use crate::capture::CaptureDriver;
use crate::server::ServerError;
use crate::server_replies::{CallStatus, CallView};
use crate::tray::model::{AudioRow, CallNow, CallPhase, Feed, LiveCallRow, ReadFailure};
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

/// Holds the newest read for every follower, and the wake for a read now. Managed state, so the
/// followers and the loop share it.
#[derive(Debug)]
pub struct LiveCalls {
    newest: watch::Sender<Arc<LiveCallsRead>>,
    wake: Notify,
}

impl Default for LiveCalls {
    fn default() -> Self {
        Self {
            newest: watch::Sender::new(Arc::new(LiveCallsRead::NotRead)),
            wake: Notify::new(),
        }
    }
}

impl LiveCalls {
    /// A receiver that sees each read from now on.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Arc<LiveCallsRead>> {
        self.newest.subscribe()
    }
}

/// Reads every 10 s, or at once when woken, until the app quits.
pub async fn run(app: AppHandle) {
    loop {
        read(&app).await;
        let live_calls = app.state::<LiveCalls>();
        tokio::select! {
            () = tokio::time::sleep(READ_EVERY) => {}
            () = live_calls.wake.notified() => {}
        }
    }
}

/// Asks the loop to read now. A menu action that stops a call calls this, so the menu and the
/// capture hear the end at once. A wake during a read is kept, so one more read follows it.
pub fn read_soon(app: &AppHandle) {
    app.state::<LiveCalls>().wake.notify_one();
}

/// Reads the live calls once, hands the read to every follower and redraws the menu's call row.
async fn read(app: &AppHandle) {
    let at = Timestamp::now();
    let calls = app.state::<DesktopState>().server().live_calls().await;
    // With call audio off there is no driver, and no audio row.
    let capture = app.try_state::<Arc<CaptureDriver>>();
    let audio_of = |call: &CallView| {
        AudioRow::of(
            capture
                .as_ref()
                .and_then(|driver| driver.call_audio_state(call.source, &call.session_ids)),
        )
    };
    let menu_call = match &calls {
        Ok(calls) => Feed::Read(CallNow::of(
            calls
                .iter()
                .filter_map(|call| live_call_row(call.clone(), audio_of(call)))
                .collect(),
        )),
        Err(error) => Feed::Failed(ReadFailure::of(error)),
    };
    app.state::<LiveCalls>()
        .newest
        .send_replace(Arc::new(LiveCallsRead::Read { at, calls }));
    tray::update(app, Rebuild::WhenChanged, |state| {
        state.show_calls(menu_call);
    });
}

/// `None` for an ended call: the live list holds none, so one there is a server fault.
fn live_call_row(call: CallView, audio: AudioRow) -> Option<LiveCallRow> {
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
        audio,
    })
}
