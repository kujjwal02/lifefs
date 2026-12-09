//! Drives the capture supervisor from the call sources. Each pass reads what each live call
//! wants (record, hold, ended), sends the supervisor the one order that gets there, and publishes
//! the calls live on this Mac to `MacCalls`. `pass_wakes` sets when the next pass runs.
//!
//! Every Stop ends in the same place. The popup's Stop and the tray's Stop each change a fact
//! this module reads (a Meet line in the outbox, a stop request, the huddle cursor), and
//! `CaptureDriver::send` is the only caller of `Supervisor::pause`. A source pause never reaches
//! a recording call: a call declined at its start has no lines, so it never asks to record.

mod call_audio;
mod call_vote;
mod huddle_server;
mod huddle_video;
mod meet_calls;
mod meet_follower;
mod moments;
mod notices;
mod orders;
mod pass_wakes;
mod quit;
mod reports;
mod server_calls;
mod server_view;
mod stop_cut;
mod stopped_folders;
mod video_permission;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use lifefs_capture_supervisor::{HelperLogFolders, HostGauges, Supervisor, WindowHint};
use lifefs_core::CallKey;
use lifefs_desktop_jobs::DesktopJobQueue;
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use telemetry::CallLogKey;

use crate::app_dirs::AppDirs;
use crate::huddle::HuddleControl;
use crate::mac_calls::MacCalls;
use crate::sibling_binary::{self, SiblingBinary};
use call_audio::CallAudio;
pub use call_audio::CaptureWish;
use huddle_server::HuddleServer;
pub use meet_calls::LiveMeetSession;
use meet_calls::MeetCalls;
pub use meet_follower::MeetSessionReader;
use pass_wakes::PassWakes;
pub use pass_wakes::ReconcileWake;
pub use quit::QuitProgress;
pub use server_view::{ServerEndCause, SessionCapture};
use video_permission::VideoPermission;
pub use video_permission::ask_screen_recording_at_launch;

/// Slack's desktop app, whose huddle window the video records.
const SLACK_BUNDLE_ID: &str = "com.tinyspeck.slackmacgap";

/// The calls the driver steers, and the folder of each call the supervisor holds a capture
/// for. A call has a folder exactly while `CallAudio::holds_capture` is true, and a window hint
/// only then too: the hint its capture holds, so the next reconcile sends only a changed one.
struct DrivenCalls {
    meet: MeetCalls,
    huddle_server: HuddleServer,
    calls: BTreeMap<CallKey, CallAudio>,
    folders: BTreeMap<CallKey, PathBuf>,
    windows: BTreeMap<CallKey, WindowHint>,
    /// The huddle call whose video last did not start, and why. A reason is logged once.
    video_skip: Option<(CallKey, huddle_video::VideoSkip)>,
}

impl DrivenCalls {
    /// The calls live on this Mac: a Meet tab heard lately, the huddle the reader follows, and
    /// any call whose audio records.
    fn live_calls(&self, now: Timestamp) -> BTreeSet<CallKey> {
        let mut live = self.meet.live_call_keys(now);
        match &self.huddle_server {
            HuddleServer::NoHuddle => {}
            HuddleServer::Followed { call_key, .. } => {
                live.insert(call_key.clone());
            }
        }
        live.extend(
            self.calls
                .iter()
                .filter(|(_, audio)| audio.is_recording())
                .map(|(call_key, _)| call_key.clone()),
        );
        live
    }

    /// The supervisor no longer holds a capture for the call.
    fn release(&mut self, call_key: &CallKey) {
        self.folders.remove(call_key);
        self.windows.remove(call_key);
    }
}

enum Driven {
    /// Boxed: the calls are large and the quit states hold nothing.
    Driving(Box<DrivenCalls>),
    /// The app is quitting and a thread is stopping every capture. No order is sent.
    Closing,
    /// Every capture got its stop, and no order is sent after it.
    Closed,
}

pub struct CaptureDriver {
    app: AppHandle,
    supervisor: Supervisor,
    job_queue: Arc<DesktopJobQueue>,
    outbox: Arc<Outbox>,
    huddle: Arc<HuddleControl>,
    call_media: PathBuf,
    driven: Mutex<Driven>,
    mac_calls: MacCalls,
    /// Woken when the server ends a call, so the next pass acts on it at once.
    reconcile_wake: ReconcileWake,
    /// Names a call in the desktop's own capture lines, as the supervisor does in its lines.
    call_log_key: CallLogKey,
    video_permission: Arc<Mutex<VideoPermission>>,
    /// Stopped call folders whose job the queue refused. Each reconcile tries them again.
    unqueued_folders: Mutex<Vec<(CallKey, PathBuf)>>,
    told_video_outages: notices::ToldVideoOutages,
}

/// Builds the supervisor and starts the reconcile loop and the report reader. With no helper
/// binary or no supervisor, call audio is off and the rest of the app runs; the menu then reads
/// the Meet sessions on its own. Either way a [`MeetSessionReader`] is managed, and the live
/// calls reach `MacCalls`. `reconcile_wake` is the one the huddle reader wakes.
pub fn start(
    app: &AppHandle,
    dirs: &AppDirs,
    outbox: Arc<Outbox>,
    huddle: Arc<HuddleControl>,
    reconcile_wake: ReconcileWake,
) {
    let mac_calls = app.state::<MacCalls>().inner().clone();
    let mut wakes = PassWakes::new(&dirs.outbox(), reconcile_wake.clone(), mac_calls.follow());
    let Some(driver) = driver(app, dirs, Arc::clone(&outbox), huddle, reconcile_wake) else {
        meet_follower::follow_menu_only(app, outbox, mac_calls, wakes);
        return;
    };
    let driver = Arc::new(driver);
    // Tauri exits the process after `RunEvent::Exit` and never drops managed state, so the
    // quit fetches the driver from here.
    app.manage(Arc::clone(&driver));
    meet_follower::follow_with_driver(app, &driver);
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
            // A panicked pass leaves the live calls as the last pass published them.
            if tauri::async_runtime::spawn_blocking(move || tick.reconcile(Timestamp::now()))
                .await
                .is_err()
            {
                crate::log::error("capture.reconcile_panicked", "a capture reconcile panicked");
            }
            wakes.next_pass().await;
        }
    });
}

fn driver(
    app: &AppHandle,
    dirs: &AppDirs,
    outbox: Arc<Outbox>,
    huddle: Arc<HuddleControl>,
    reconcile_wake: ReconcileWake,
) -> Option<CaptureDriver> {
    let call_log_key = call_log_key(dirs)?;
    let job_queue = match DesktopJobQueue::open(&dirs.desktop_jobs()) {
        Ok(job_queue) => Arc::new(job_queue),
        Err(error) => {
            tracing::error!(exception.message = %error, "the desktop job queue did not open");
            return None;
        }
    };
    let supervisor = supervisor(dirs, call_log_key.clone(), Arc::clone(&job_queue))?;
    Some(CaptureDriver {
        app: app.clone(),
        supervisor,
        job_queue,
        outbox,
        huddle,
        call_media: dirs.call_media(),
        driven: Mutex::new(Driven::Driving(Box::new(DrivenCalls {
            meet: MeetCalls::new(),
            huddle_server: HuddleServer::NoHuddle,
            calls: BTreeMap::new(),
            folders: BTreeMap::new(),
            windows: BTreeMap::new(),
            video_skip: None,
        }))),
        mac_calls: app.state::<MacCalls>().inner().clone(),
        reconcile_wake,
        call_log_key,
        video_permission: Arc::new(Mutex::new(VideoPermission::Unread)),
        unqueued_folders: Mutex::new(Vec::new()),
        told_video_outages: notices::ToldVideoOutages::default(),
    })
}

impl CaptureDriver {
    /// One pass, which ends by publishing the calls live on this Mac.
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
        // Held before the pause below closes the capture, so that close runs the cut.
        for (call_key, at) in driving.meet.take_popup_stops() {
            self.cut_call(&call_key, at);
        }
        let huddle = self.huddle_wish();
        driving.huddle_server.see(huddle.as_ref(), now);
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
        self.mac_calls.publish(driving.live_calls(now));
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
        if order.is_none() {
            self.log_unordered_moment(&call_key, (current, wish, next));
        }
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
            CallAudio::HeldUnstarted
            | CallAudio::Recording
            | CallAudio::Held
            | CallAudio::StartDue { .. }
            | CallAudio::HeldStartDue { .. }
            | CallAudio::ResumeDue { .. } => {
                driving.calls.insert(call_key, next);
            }
        }
    }

    /// The supervisor's book of live helpers and recording calls, for the host sampler.
    pub fn host_gauges(&self) -> HostGauges {
        self.supervisor.host_gauges()
    }

    /// The Meet sessions as of the last reconcile. Empty while the app quits.
    fn live_meet_sessions(&self, now: Timestamp) -> Vec<LiveMeetSession> {
        match &*self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
            Driven::Driving(driving) => driving.meet.live_sessions(now),
            Driven::Closing | Driven::Closed => Vec::new(),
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
}

/// The supervisor over the helper binary beside the app, with its own outbox handle.
fn supervisor(
    dirs: &AppDirs,
    call_log_key: CallLogKey,
    job_queue: Arc<DesktopJobQueue>,
) -> Option<Supervisor> {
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
        // The Stops and resumes a call folder does not take wait in the job queue.
        Arc::new(stop_cut::QueueMarks(job_queue)),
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
