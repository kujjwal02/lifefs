//! The server's live calls, read in one place. The menu's call row and the capture driver both
//! follow this read, so the app sends one `GET /calls/live` per read, not one each, at the pace
//! `server_pace` sets: every 30 s with no call, every 10 s in one. It runs apart
//! from the menu's other reads in `server_watch`, which run in sequence, so a slow notes read
//! never delays the capture's view of a call the server ended. One task does every read, so reads
//! never overlap and an older read can never land after a newer one.
//!
//! A second task reads the detector feed's snapshot of each live call every second, with no
//! server read, so the menu's caption and problem rows stay current while it is open. With no
//! call row to watch it skips the redraw.

use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_detectors::TraceKey;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{Notify, watch};
use tokio::time::MissedTickBehavior;

use crate::DesktopState;
use crate::call_stop::StopTarget;
use crate::capture::CaptureDriver;
use crate::detectors::DetectorFeed;
use crate::server::ServerError;
use crate::server_replies::{CallStatus, CallView};
use crate::tray::model::{AudioRow, CallNow, CallPhase, CallWatch, Feed, LiveCallRow, ReadFailure};
use crate::tray::{self, Rebuild};

/// A problem row appears this long after the detectors raise it, at most.
const WATCH_EVERY: Duration = Duration::from_secs(1);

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

/// Reads at the `server_pace` interval, or at once when woken, until the app quits. Reads the
/// detector feed every second beside it.
pub async fn run(app: AppHandle) {
    tauri::async_runtime::spawn(watch_calls(app.clone()));
    loop {
        let read_at = Instant::now();
        read(&app).await;
        let live_calls = app.state::<LiveCalls>();
        tokio::select! {
            () = crate::server_pace::wait_for_next_read(&app, read_at) => {}
            () = live_calls.wake.notified() => {}
        }
    }
}

/// Asks the loop to read now. A menu action that stops a call calls this, so the menu and the
/// capture hear the end at once. A wake during a read is kept, so one more read follows it.
pub fn read_soon(app: &AppHandle) {
    app.state::<LiveCalls>().wake.notify_one();
}

/// Reads each live call's detector snapshot every second until the app quits. A call with no
/// problem and no caption changes nothing, so the menu is redrawn only when a row changed. With
/// no call row to watch, the tick builds no menu model at all: that is the app's idle state.
async fn watch_calls(app: AppHandle) {
    let mut ticks = tokio::time::interval(WATCH_EVERY);
    // After a sleep one read catches up; a burst of reads would show the same rows.
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if !tray::is_watching_calls(&app) {
            continue;
        }
        let now = Timestamp::now();
        let feed = app.try_state::<DetectorFeed>();
        tray::update(&app, Rebuild::WhenChanged, |state| {
            state.show_watches(|traces| watch_of(feed.as_deref(), traces, now));
        });
    }
}

/// What the detectors see of the call with `traces` at `now`. Unwatched before the feed runs.
fn watch_of(feed: Option<&DetectorFeed>, traces: &[TraceKey], now: Timestamp) -> CallWatch {
    let Some(feed) = feed else {
        return CallWatch::Unwatched;
    };
    CallWatch::of(traces.iter().filter_map(|trace| feed.snapshot(trace)), now)
}

/// Reads the live calls once, hands the read to every follower and redraws the menu's call row.
async fn read(app: &AppHandle) {
    let at = Timestamp::now();
    let calls = app.state::<DesktopState>().server().live_calls().await;
    // With call audio off there is no driver: no audio row, and no detector trace of the call.
    let capture = app.try_state::<Arc<CaptureDriver>>();
    let feed = app.try_state::<DetectorFeed>();
    let row_of = |call: &CallView| {
        let driver = capture.as_ref();
        let audio = AudioRow::of(
            driver.and_then(|driver| driver.call_audio_state(call.source, &call.session_ids)),
        );
        let traces = driver.map_or_else(Vec::new, |driver| {
            driver.call_traces(call.source, &call.session_ids)
        });
        let watch = watch_of(feed.as_deref(), &traces, at);
        live_call_row(call.clone(), audio, traces, watch)
    };
    let menu_call = match &calls {
        Ok(calls) => Feed::Read(CallNow::of(calls.iter().filter_map(row_of).collect())),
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
fn live_call_row(
    call: CallView,
    audio: AudioRow,
    traces: Vec<TraceKey>,
    watch: CallWatch,
) -> Option<LiveCallRow> {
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
        traces,
        watch,
    })
}
