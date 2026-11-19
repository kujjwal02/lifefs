//! Drives the capture supervisor from the call sources. Twice a second it reads what each live
//! call wants (record, hold, ended) and sends the supervisor the one order that gets there.
//!
//! Every pause path ends in the same place. The popup's Stop, the tray's Stop, the tray's pause
//! item, a source switch in Settings and a switch adopted from the server each change a fact
//! this module reads (a Meet line in the outbox, a stop request, the switch log, the huddle
//! reader's view), and `CaptureDriver::send` is the only caller of `Supervisor::pause`.

mod call_audio;
mod meet_calls;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_capture_supervisor::{CaptureError, CaptureReport, HelperLogFolders, Supervisor};
use lifefs_core::CallKey;
use lifefs_desktop_jobs::DesktopJobQueue;
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use tokio::sync::broadcast::error::RecvError;

use crate::app_dirs::AppDirs;
use crate::huddle::HuddleControl;
use crate::sibling_binary::{self, SiblingBinary};
use crate::source_switches::SourceSwitches;
pub use call_audio::CaptureWish;
use call_audio::{CallAudio, CaptureOrder};
use meet_calls::MeetCalls;

/// A popup Stop reaches the outbox in well under a second; this bounds what is recorded after.
const RECONCILE_EVERY: Duration = Duration::from_millis(500);

enum Driven {
    Driving {
        meet: MeetCalls,
        calls: BTreeMap<CallKey, CallAudio>,
    },
    /// The app is quitting. Every capture got its stop, and no order is sent after it.
    Closed,
}

pub struct CaptureDriver {
    supervisor: Supervisor,
    job_queue: DesktopJobQueue,
    outbox: Arc<Outbox>,
    switches: Arc<SourceSwitches>,
    huddle: Arc<HuddleControl>,
    driven: Mutex<Driven>,
    /// Stopped call folders whose job the queue refused. Each reconcile tries them again.
    unqueued_folders: Mutex<Vec<(CallKey, PathBuf)>>,
}

/// Builds the supervisor and starts the reconcile loop and the report reader. With no helper
/// binary or no supervisor, call audio is off and the rest of the app runs.
pub fn start(
    app: &AppHandle,
    dirs: &AppDirs,
    outbox: Arc<Outbox>,
    switches: Arc<SourceSwitches>,
    huddle: Arc<HuddleControl>,
) {
    let Some(driver) = driver(dirs, outbox, switches, huddle) else {
        return;
    };
    let driver = Arc::new(driver);
    // Tauri exits the process after `RunEvent::Exit` and never drops managed state, so the
    // exit arm fetches the driver from here and calls `stop_all`.
    app.manage(Arc::clone(&driver));
    // Subscribed before the first start, so no report is missed.
    let reports = driver.supervisor.reports();
    tauri::async_runtime::spawn(follow_reports(Arc::clone(&driver), reports));
    let call_media = dirs.call_media();
    tauri::async_runtime::spawn(async move {
        // Before the first reconcile no capture runs, so every call folder is a stopped one.
        let scan = Arc::clone(&driver);
        if tauri::async_runtime::spawn_blocking(move || scan.enqueue_stopped_folders(&call_media))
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
    dirs: &AppDirs,
    outbox: Arc<Outbox>,
    switches: Arc<SourceSwitches>,
    huddle: Arc<HuddleControl>,
) -> Option<CaptureDriver> {
    let helper = match sibling_binary::locate(SiblingBinary::CaptureHelper) {
        Ok(helper) => helper,
        Err(_) => {
            crate::log::error(
                "capture.helper_missing",
                "the lifefs-capture binary was not found, so call audio is off",
            );
            return None;
        }
    };
    // The supervisor owns its own handle on the outbox file; SQLite's WAL lets both write.
    let Ok(supervisor_outbox) = Outbox::open(&dirs.outbox()) else {
        crate::log::error("outbox.open_failed", "no outbox for the capture supervisor");
        return None;
    };
    let supervisor = match Supervisor::new(
        &helper,
        HelperLogFolders {
            log: dirs.logs(),
            debug: dirs.crash_dumps(),
        },
        supervisor_outbox,
        &dirs.capture_segments(),
        &dirs.call_media(),
    ) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            tracing::error!(exception.message = %error, "the capture supervisor did not start");
            return None;
        }
    };
    let job_queue = match DesktopJobQueue::open(&dirs.desktop_jobs()) {
        Ok(job_queue) => job_queue,
        Err(error) => {
            tracing::error!(exception.message = %error, "the desktop job queue did not open");
            return None;
        }
    };
    Some(CaptureDriver {
        supervisor,
        job_queue,
        outbox,
        switches,
        huddle,
        driven: Mutex::new(Driven::Driving {
            meet: MeetCalls::new(),
            calls: BTreeMap::new(),
        }),
        unqueued_folders: Mutex::new(Vec::new()),
    })
}

impl CaptureDriver {
    /// Queues a job for every call folder on disk. A quit, a crash or a dropped report can leave
    /// a stopped call with no job, and the queue ignores a folder it already has.
    fn enqueue_stopped_folders(&self, call_media: &Path) {
        let Ok(folders) = std::fs::read_dir(call_media) else {
            crate::log::warn(
                "capture.call_media_unread",
                "could not list the call folders, so a stopped call may lack its job",
            );
            return;
        };
        for folder in folders.flatten().map(|entry| entry.path()) {
            let call_key = folder
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(call_key_of_folder);
            match call_key {
                // A folder with no WAV file has no audio to transcribe.
                Some(call_key) if has_wav_file(&folder) => self.enqueue(call_key, folder),
                Some(_) | None => {}
            }
        }
    }

    /// Queues the folder's job. A folder the queue refuses is kept for the next reconcile.
    fn enqueue(&self, call_key: CallKey, folder: PathBuf) {
        match self.job_queue.enqueue_call_media(&call_key, &folder) {
            Ok(()) => tracing::info!("queued a call's audio for transcription"),
            Err(error) => {
                tracing::error!(
                    exception.message = %error,
                    "could not queue a call's audio for transcription; trying again"
                );
                self.unqueued_folders
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((call_key, folder));
            }
        }
    }

    /// Tries each refused folder again. The first refusal is logged; a repeat is silent, so a
    /// broken queue does not write two log lines a second.
    fn retry_unqueued_folders(&self) {
        let mut unqueued = self
            .unqueued_folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        unqueued.retain(|(call_key, folder)| {
            let is_queued = self.job_queue.enqueue_call_media(call_key, folder).is_ok();
            if is_queued {
                tracing::info!("queued a call's audio for transcription after a retry");
            }
            !is_queued
        });
    }

    fn reconcile(&self, now: Timestamp) {
        self.retry_unqueued_folders();
        let mut driven = self.driven.lock().unwrap_or_else(PoisonError::into_inner);
        let (meet, calls) = match &mut *driven {
            Driven::Driving { meet, calls } => (meet, calls),
            // A start after the quit's stops would leave a helper and a folder with no job.
            Driven::Closed => return,
        };
        let known: Vec<CallKey> = calls.keys().cloned().collect();
        let mut wishes = match meet.wishes(&self.outbox, &self.switches, now) {
            Ok(wishes) => wishes,
            Err(_) => {
                crate::log::warn(
                    "capture.meet_lines_unread",
                    "could not read the Meet lines, so every call's audio is held",
                );
                // Which calls are live is unknown, so none may record and none is ended.
                known
                    .iter()
                    .map(|call_key| (call_key.clone(), CaptureWish::Hold))
                    .collect()
            }
        };
        if let Some((call_key, wish)) = self.huddle_wish() {
            wishes.insert(call_key, wish);
        }
        for call_key in known {
            // An ended call is one no source reports any more.
            wishes.entry(call_key).or_insert(CaptureWish::Ended);
        }
        for (call_key, wish) in wishes {
            let current = calls.get(&call_key).copied().unwrap_or(CallAudio::Absent);
            let (wanted, order) = current.step(wish);
            let next = match order {
                Some(order) => self.send(&call_key, order, current, wanted),
                None => wanted,
            };
            if next != current {
                log_transition(current, next);
            }
            match next {
                CallAudio::Absent => {
                    calls.remove(&call_key);
                }
                CallAudio::Recording | CallAudio::Held | CallAudio::Refused => {
                    calls.insert(call_key, next);
                }
            }
        }
    }

    /// The huddle the reader follows, if any. The call key is the huddle id, which is also the
    /// huddle's session id on the server.
    fn huddle_wish(&self) -> Option<(CallKey, CaptureWish)> {
        let (huddle_id, wish) = self.huddle.capture_wish()?;
        match CallKey::parse(huddle_id.as_str()) {
            Ok(call_key) => Some((call_key, wish)),
            Err(_) => {
                crate::log::warn(
                    "capture.call_key_invalid",
                    "a huddle id is not a call key, so its audio is not recorded",
                );
                None
            }
        }
    }

    /// Sends one order and returns the state the call is in after it. This is the only place
    /// that calls `Supervisor::pause`.
    fn send(
        &self,
        call_key: &CallKey,
        order: CaptureOrder,
        current: CallAudio,
        wanted: CallAudio,
    ) -> CallAudio {
        let sent = match order {
            CaptureOrder::Start => self.supervisor.start(call_key.clone()).map(|_folder| ()),
            CaptureOrder::Pause => self.supervisor.pause(call_key),
            CaptureOrder::Resume => self.supervisor.resume(call_key),
            CaptureOrder::Stop => self.supervisor.stop(call_key),
        };
        let Err(error) = sent else {
            return wanted;
        };
        tracing::error!(
            exception.message = %error,
            capture.order = order_name(order),
            "the capture supervisor refused an order"
        );
        match order {
            CaptureOrder::Start | CaptureOrder::Resume => CallAudio::Refused,
            // A pause that fails must still stop the samples. A stop that fails too leaves the
            // call as it was, so the next reconcile sends the pause again.
            CaptureOrder::Pause => match self.supervisor.stop(call_key) {
                Ok(()) => CallAudio::Refused,
                Err(_) => {
                    crate::log::error(
                        "capture.pause_and_stop_failed",
                        "a paused call's audio could not be paused or stopped; trying again",
                    );
                    current
                }
            },
            // The supervisor holds no capture for the call after these two, so the call is
            // forgotten. After any other error it may still hold one: the call stays as it was
            // and the next reconcile sends the stop again.
            CaptureOrder::Stop => {
                if matches!(error, CaptureError::NotCapturing | CaptureError::NoAnswer) {
                    wanted
                } else {
                    current
                }
            }
        }
    }

    fn take_report(&self, report: CaptureReport) {
        match report {
            CaptureReport::Started { .. } => tracing::info!("call audio capture started"),
            CaptureReport::Stopped { call_key, folder } => {
                // The reconcile holds this lock for a whole pass and forgets a call it stops,
                // so a call still recording or held here was paused, not ended: its folder is
                // not done. A refused call never records again, so its folder is done.
                let audio = match &*self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
                    Driven::Driving { calls, .. } => {
                        calls.get(&call_key).copied().unwrap_or(CallAudio::Absent)
                    }
                    // The quit stopped every call, so every folder is done.
                    Driven::Closed => CallAudio::Absent,
                };
                match audio {
                    CallAudio::Recording | CallAudio::Held => return,
                    CallAudio::Absent | CallAudio::Refused => {}
                }
                self.enqueue(call_key, folder);
            }
            CaptureReport::StoppedEmpty { .. } => {
                tracing::info!("call audio capture ended with no audio to transcribe");
            }
            CaptureReport::Failed { call_key } => {
                crate::log::error(
                    "capture.failed",
                    "call audio capture failed after its restarts; the call has captions only",
                );
                match &mut *self.driven.lock().unwrap_or_else(PoisonError::into_inner) {
                    Driven::Driving { calls, .. } => {
                        calls.insert(call_key.clone(), CallAudio::Refused);
                    }
                    Driven::Closed => {}
                }
                // Frees the call key in the supervisor. The lock is not held: a stop can
                // take 12 s, and a pause of another call must not wait for it.
                if self.supervisor.stop(&call_key).is_err() {
                    crate::log::warn(
                        "capture.stop_after_failure_failed",
                        "could not stop a failed call's capture",
                    );
                }
            }
            CaptureReport::BothStemsSilent { .. } => crate::log::warn(
                "capture.both_stems_silent",
                "both stems of a call are silent",
            ),
        }
    }

    /// Stops every capture, for the app's quit: a helper must not outlive the app.
    pub fn stop_all(&self) {
        // The lock is released before the stops, so each `Stopped` report can queue its job
        // while the next call stops.
        let closed = std::mem::replace(
            &mut *self.driven.lock().unwrap_or_else(PoisonError::into_inner),
            Driven::Closed,
        );
        let calls = match closed {
            Driven::Driving { calls, .. } => calls,
            Driven::Closed => return,
        };
        for (call_key, audio) in calls {
            match audio {
                CallAudio::Recording | CallAudio::Held => {
                    if self.supervisor.stop(&call_key).is_err() {
                        crate::log::error(
                            "capture.stop_at_quit_failed",
                            "could not stop a call's audio at quit",
                        );
                    }
                }
                CallAudio::Absent | CallAudio::Refused => {}
            }
        }
    }
}

async fn follow_reports(
    driver: Arc<CaptureDriver>,
    mut reports: tokio::sync::broadcast::Receiver<CaptureReport>,
) {
    loop {
        match reports.recv().await {
            Ok(report) => {
                let taker = Arc::clone(&driver);
                // The queue write is file I/O.
                if tauri::async_runtime::spawn_blocking(move || taker.take_report(report))
                    .await
                    .is_err()
                {
                    crate::log::error("capture.report_panicked", "a capture report panicked");
                }
            }
            Err(RecvError::Lagged(_)) => crate::log::error(
                "capture.reports_lagged",
                "capture reports were dropped; a stopped call may lack its transcription job",
            ),
            Err(RecvError::Closed) => return,
        }
    }
}

/// The call key of a call folder. `Supervisor::start` names the folder `{call_key}-{started_at}`
/// with the start as `%Y%m%dT%H%M%SZ`. A call key may hold `-`, so the split is at the last one.
fn call_key_of_folder(folder_name: &str) -> Option<CallKey> {
    let (call_key, started_at) = folder_name.rsplit_once('-')?;
    let is_start_time = started_at.len() == 16
        && started_at
            .bytes()
            .enumerate()
            .all(|(index, byte)| match index {
                8 => byte == b'T',
                15 => byte == b'Z',
                _ => byte.is_ascii_digit(),
            });
    if !is_start_time {
        return None;
    }
    CallKey::parse(call_key).ok()
}

fn has_wav_file(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|files| {
        files.flatten().any(|file| {
            file.path()
                .extension()
                .is_some_and(|extension| extension == "wav")
        })
    })
}

fn log_transition(from: CallAudio, to: CallAudio) {
    tracing::info!(
        lifecycle.name = "call_audio",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "call audio changed state"
    );
}

const fn order_name(order: CaptureOrder) -> &'static str {
    match order {
        CaptureOrder::Start => "start",
        CaptureOrder::Pause => "pause",
        CaptureOrder::Resume => "resume",
        CaptureOrder::Stop => "stop",
    }
}
