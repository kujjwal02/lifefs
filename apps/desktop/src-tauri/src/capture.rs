//! Drives the capture supervisor from the call sources. Twice a second it reads what each live
//! call wants (record, hold, ended) and sends the supervisor the one order that gets there.
//!
//! Every Stop ends in the same place. The popup's Stop and the tray's Stop each change a fact
//! this module reads (a Meet line in the outbox, a stop request, the huddle cursor), and
//! `CaptureDriver::send` is the only caller of `Supervisor::pause`. A source pause never reaches
//! a recording call: a call declined at its start has no lines, so it never asks to record.

mod call_audio;
mod meet_calls;
mod notices;
mod orders;
mod quit;
mod reports;
mod server_calls;
mod stopped_folders;
mod video_permission;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_capture_supervisor::{HelperLogFolders, Supervisor, WindowHint};
use lifefs_core::CallKey;
use lifefs_desktop_jobs::DesktopJobQueue;
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use telemetry::CallLogKey;

use crate::app_dirs::AppDirs;
use crate::huddle::{HuddleControl, HuddleWindowSeen};
use crate::sibling_binary::{self, SiblingBinary};
use call_audio::CallAudio;
pub use call_audio::CaptureWish;
use meet_calls::MeetCalls;
pub use quit::QuitProgress;
use video_permission::VideoPermission;

/// A popup Stop reaches the outbox in well under a second; this bounds what is recorded after.
const RECONCILE_EVERY: Duration = Duration::from_millis(500);
/// Slack's desktop app, whose huddle window the video records.
const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";

/// The calls the driver steers, and the folder of each call the supervisor holds a capture
/// for. A call has a folder exactly while `CallAudio::holds_capture` is true, and a window hint
/// only then too: the hint its capture holds, so the next reconcile sends only a changed one.
struct DrivenCalls {
    meet: MeetCalls,
    calls: BTreeMap<CallKey, CallAudio>,
    folders: BTreeMap<CallKey, PathBuf>,
    windows: BTreeMap<CallKey, WindowHint>,
}

impl DrivenCalls {
    /// The supervisor no longer holds a capture for the call.
    fn release(&mut self, call_key: &CallKey) {
        self.folders.remove(call_key);
        self.windows.remove(call_key);
    }
}

enum Driven {
    Driving(DrivenCalls),
    /// The app is quitting and a thread is stopping every capture. No order is sent.
    Closing,
    /// Every capture got its stop, and no order is sent after it.
    Closed,
}

pub struct CaptureDriver {
    app: AppHandle,
    supervisor: Supervisor,
    job_queue: DesktopJobQueue,
    outbox: Arc<Outbox>,
    huddle: Arc<HuddleControl>,
    call_media: PathBuf,
    driven: Mutex<Driven>,
    /// Names a call in the desktop's own capture lines, as the supervisor does in its lines.
    call_log_key: CallLogKey,
    video_permission: Arc<Mutex<VideoPermission>>,
    /// Stopped call folders whose job the queue refused. Each reconcile tries them again.
    unqueued_folders: Mutex<Vec<(CallKey, PathBuf)>>,
}

/// Builds the supervisor and starts the reconcile loop and the report reader. With no helper
/// binary or no supervisor, call audio is off and the rest of the app runs.
pub fn start(app: &AppHandle, dirs: &AppDirs, outbox: Arc<Outbox>, huddle: Arc<HuddleControl>) {
    let Some(driver) = driver(app, dirs, outbox, huddle) else {
        return;
    };
    let driver = Arc::new(driver);
    // Tauri exits the process after `RunEvent::Exit` and never drops managed state, so the
    // quit fetches the driver from here.
    app.manage(Arc::clone(&driver));
    // Subscribed before the first start, so no report is missed.
    let reports = driver.supervisor.reports();
    tauri::async_runtime::spawn(reports::follow_reports(Arc::clone(&driver), reports));
    tauri::async_runtime::spawn(server_calls::follow_server_calls(
        app.clone(),
        Arc::clone(&driver),
    ));
    tauri::async_runtime::spawn(async move {
        // Before the first reconcile no capture runs, so every call folder is a stopped one.
        let scan = Arc::clone(&driver);
        if tauri::async_runtime::spawn_blocking(move || scan.enqueue_stopped_folders())
            .await
            .is_err()
        {
            crate::log::error(
                "capture.folder_scan_panicked",
                "the call folder scan panicked",
            );
        }
        loop {
            let tick = Arc::clone(&driver);
            if tauri::async_runtime::spawn_blocking(move || tick.reconcile(Timestamp::now()))
                .await
                .is_err()
            {
                crate::log::error("capture.reconcile_panicked", "a capture reconcile panicked");
            }
            tokio::time::sleep(RECONCILE_EVERY).await;
        }
    });
}

fn driver(
    app: &AppHandle,
    dirs: &AppDirs,
    outbox: Arc<Outbox>,
    huddle: Arc<HuddleControl>,
) -> Option<CaptureDriver> {
    let call_log_key = call_log_key(dirs)?;
    let supervisor = supervisor(dirs, call_log_key.clone())?;
    let job_queue = match DesktopJobQueue::open(&dirs.desktop_jobs()) {
        Ok(job_queue) => job_queue,
        Err(error) => {
            tracing::error!(exception.message = %error, "the desktop job queue did not open");
            return None;
        }
    };
    Some(CaptureDriver {
        app: app.clone(),
        supervisor,
        job_queue,
        outbox,
        huddle,
        call_media: dirs.call_media(),
        driven: Mutex::new(Driven::Driving(DrivenCalls {
            meet: MeetCalls::new(),
            calls: BTreeMap::new(),
            folders: BTreeMap::new(),
            windows: BTreeMap::new(),
        })),
        call_log_key,
        video_permission: Arc::new(Mutex::new(VideoPermission::Unread)),
        unqueued_folders: Mutex::new(Vec::new()),
    })
}

impl CaptureDriver {
    fn reconcile(&self, now: Timestamp) {
        self.retry_unqueued_folders();
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let driving = match &mut *driven {
            Driven::Driving(driving) => driving,
            // A start after the quit's stops would leave a helper and a folder with no job.
            Driven::Closing | Driven::Closed => return,
        };
        let known: Vec<CallKey> = driving.calls.keys().cloned().collect();
        let mut wishes = driving.meet.wishes(&self.outbox, now).unwrap_or_else(|_| {
            crate::log::warn(
                "capture.meet_lines_unread",
                "could not read the Meet lines, so every call's audio is held",
            );
            // Which calls are live is unknown, so none may record and none is ended.
            known
                .iter()
                .map(|call_key| (call_key.clone(), CaptureWish::Hold))
                .collect()
        });
        let huddle = self.huddle_wish();
        if let Some((call_key, wish)) = huddle.clone() {
            wishes.insert(call_key, wish);
        }
        for call_key in known {
            // An ended call is one no source reports any more.
            wishes.entry(call_key).or_insert(CaptureWish::Ended);
        }
        for (call_key, wish) in wishes {
            self.drive(driving, call_key, wish, now);
        }
        if let Some((call_key, _wish)) = huddle {
            let state = driving
                .calls
                .get(&call_key)
                .copied()
                .unwrap_or(CallAudio::Absent);
            self.start_huddle_video(driving, &call_key, state);
        }
    }

    /// Steps one call and sends its order.
    fn drive(
        &self,
        driving: &mut DrivenCalls,
        call_key: CallKey,
        wish: CaptureWish,
        now: Timestamp,
    ) {
        let current = driving
            .calls
            .get(&call_key)
            .copied()
            .unwrap_or(CallAudio::Absent);
        let (wanted, order) = current.step(wish, now);
        let next = match order {
            Some(order) => self.send(driving, &call_key, order, current, wanted, now),
            None => wanted,
        };
        if next != current {
            log_transition(current, next);
        }
        if !next.holds_capture() {
            driving.release(&call_key);
        }
        match next {
            CallAudio::Absent => {
                driving.calls.remove(&call_key);
            }
            CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::ResumeDue { .. }
            | CallAudio::GaveUp => {
                driving.calls.insert(call_key, next);
            }
        }
    }

    /// The huddle the reader follows, if any. The call key is the huddle id, which is also the
    /// huddle's session id on the server.
    fn huddle_wish(&self) -> Option<(CallKey, CaptureWish)> {
        let (huddle_id, wish) = self.huddle.capture_wish()?;
        let Ok(call_key) = CallKey::parse(huddle_id.as_str()) else {
            crate::log::warn(
                "capture.call_key_invalid",
                "a huddle id is not a call key, so its audio is not recorded",
            );
            return None;
        };
        Some((call_key, wish))
    }

    /// Names the huddle's window to the supervisor, which starts window video beside an open
    /// audio segment. A hint goes out only when it differs from the one the capture holds. The
    /// first huddle that records asks for Screen Recording; with it denied, no hint is sent.
    fn start_huddle_video(&self, driving: &mut DrivenCalls, call_key: &CallKey, state: CallAudio) {
        match state {
            CallAudio::Recording => {}
            CallAudio::Absent
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::ResumeDue { .. }
            | CallAudio::GaveUp => return,
        }
        let log_id = || self.call_log_key.log_id(call_key.as_str());
        if !video_permission::allows_video(&self.app, &self.video_permission, log_id) {
            return;
        }
        let HuddleWindowSeen::Seen { huddle_id, window } = self.huddle.window_seen() else {
            return;
        };
        // A window of an earlier huddle shows another conversation.
        if huddle_id.as_str() != call_key.as_str() {
            return;
        }
        // Without the id a title could pick a conversation window, which shows private messages.
        let Some(window_id) = window.window_id else {
            return;
        };
        let window_hint = WindowHint {
            bundle_id: SLACK_BUNDLE_ID.to_owned(),
            title: Some(window.title),
            pid: Some(window.pid),
            window_id,
        };
        if driving.windows.get(call_key) == Some(&window_hint) {
            return;
        }
        match self
            .supervisor
            .set_video_window(call_key, window_hint.clone())
        {
            Ok(()) => {
                driving.windows.insert(call_key.clone(), window_hint);
            }
            Err(error) => {
                tracing::warn!(exception.message = %error, "the huddle window did not reach video");
            }
        }
    }
}

/// The supervisor over the helper binary beside the app, with its own outbox handle.
fn supervisor(dirs: &AppDirs, call_log_key: CallLogKey) -> Option<Supervisor> {
    let Ok(helper) = sibling_binary::locate(SiblingBinary::CaptureHelper) else {
        crate::log::error(
            "capture.helper_missing",
            "the lifefs-capture binary was not found, so call audio is off",
        );
        return None;
    };
    // The supervisor owns its own handle on the outbox file; SQLite's WAL lets both write.
    let Ok(supervisor_outbox) = Outbox::open(&dirs.outbox()) else {
        crate::log::error("outbox.open_failed", "no outbox for the capture supervisor");
        return None;
    };
    match Supervisor::new(
        &helper,
        HelperLogFolders {
            log: dirs.logs(),
            debug: dirs.crash_dumps(),
        },
        supervisor_outbox,
        &dirs.capture_segments(),
        &dirs.call_media(),
        call_log_key,
    ) {
        Ok(supervisor) => Some(supervisor),
        Err(error) => {
            tracing::error!(exception.message = %error, "the capture supervisor did not start");
            None
        }
    }
}

fn call_log_key(dirs: &AppDirs) -> Option<CallLogKey> {
    match CallLogKey::load_or_create(dirs.data_dir()) {
        Ok(call_log_key) => Some(call_log_key),
        Err(error) => {
            tracing::error!(exception.message = %error, "no call log key, so call audio is off");
            None
        }
    }
}

fn log_transition(from: CallAudio, to: CallAudio) {
    tracing::info!(
        lifecycle.name = "call_audio",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "call audio changed state"
    );
}
