//! Runs the Slack huddle caption reader in the app. While the user has a huddle stopped, it sends
//! the huddle's life but not its content. A huddle that starts while `slack-huddle` is paused is
//! declined and sends nothing (decision 72). Its lines and its cursor go into the outbox, and the
//! cursor comes back as `resume` at the next start (E6).

mod alerts;
mod call_lines;
mod channel_secret;
mod cursor;
mod cursor_on_server;
mod lines;
mod reader_notices;
mod reader_view;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_huddle_captions::{
    ChannelKeys, HuddleId, HuddleWindow, Resume, StoppedHuddle, WatchPaths, WatchSettings,
};
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use telemetry::CallLogKey;
use tokio::sync::{mpsc, watch};

use crate::DesktopState;
use crate::capture::{CaptureWish, ReconcileWake};
use crate::device_pauses::{DevicePauses, DeviceSource};
use call_lines::HuddleCallLines;
use cursor::{CursorEvent, HuddleCursor};
use reader_notices::{NoticeTask, ReaderMessage};
use reader_view::{ReaderEvent, ReaderView};

/// The example's wait before it says no huddle is open, kept for the same live check.
const NO_WINDOW_AFTER: Duration = Duration::from_secs(5);
/// How often an unusable channel secret file is read again, so a fixed file needs no restart.
const KEY_RETRY: Duration = Duration::from_secs(5);

/// Whether a menu Resume reached the huddle it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HuddleResume {
    Resumed,
    /// The reader holds no Stop of that huddle: it ended, or the reader follows another.
    NotStopped,
}

/// The window the watcher last confirmed as a huddle's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HuddleWindowSeen {
    Unseen,
    Seen {
        huddle_id: HuddleId,
        window: HuddleWindow,
    },
}

/// What the menu tells the user about huddle capture. `KeyUnreadable` means huddle capture is
/// off until the user fixes or removes the channel secret file at `path`; the reader reads it
/// again every few seconds. `Declined` means the open huddle started while Slack huddles was
/// paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HuddleNotice {
    Nothing,
    KeyUnreadable {
        path: String,
    },
    /// The outbox cannot be read, so the reader does not start.
    OutboxUnreadable,
    Declined,
}

/// What the reader thread reads before each poll, and what a Stop changes.
pub struct HuddleControl {
    view: Mutex<ReaderView>,
    window: Mutex<HuddleWindowSeen>,
    /// The newest cursor, with a Stop in it. The outbox and the server store it.
    cursor: watch::Sender<HuddleCursor>,
    pauses: Arc<DevicePauses>,
    messages: mpsc::UnboundedSender<ReaderMessage>,
    /// Woken when `capture_wish` may have changed, so a huddle's start reaches the capture at once.
    reconcile_wake: ReconcileWake,
}

impl HuddleControl {
    /// A Stop on a huddle call, from the menu or relayed from another client by the capture:
    /// the reader keeps reading but sends no content seen from `stopped_at`, the server's stop
    /// time, so a relay that lands seconds after the Stop still cuts at it. The cursor steps
    /// here, not on the notice task, so no line seen after the Stop's time passes the outbox
    /// gate while the step waits in a queue. A session id that is no huddle id names no huddle
    /// this reader follows.
    pub fn stop(&self, session_id: &str, stopped_at: Timestamp) {
        let Ok(huddle_id) = HuddleId::parse(session_id) else {
            crate::log::warn(
                "huddle.stop_session_invalid",
                "a Stop named a huddle call whose session id is not a huddle id",
            );
            return;
        };
        let event = CursorEvent::StopRequested {
            huddle_id,
            at: stopped_at,
        };
        self.cursor
            .send_modify(|cursor| *cursor = cursor.clone().step(event));
        self.reconcile_wake.wake();
        if !matches!(*self.cursor.borrow(), HuddleCursor::Stopped { .. }) {
            tracing::info!("a Stop named a huddle the reader no longer follows");
        }
    }

    /// The menu's Resume of its Stop of `session_id`, pressed at `resumed_at`: the reader sends
    /// the huddle's content again from its next poll, and the capture records again, while content
    /// seen between the Stop and `resumed_at` is still not sent (decision 104). Only the stopped
    /// huddle the reader still follows resumes; any other changes nothing. Returns whether it
    /// resumed.
    pub fn resume(&self, session_id: &str, resumed_at: Timestamp) -> HuddleResume {
        let Ok(huddle_id) = HuddleId::parse(session_id) else {
            crate::log::warn(
                "huddle.resume_session_invalid",
                "a Resume named a huddle call whose session id is not a huddle id",
            );
            return HuddleResume::NotStopped;
        };
        let event = CursorEvent::ResumeRequested {
            huddle_id,
            at: resumed_at,
        };
        let mut resume = HuddleResume::NotStopped;
        self.cursor.send_modify(|cursor| {
            let next = cursor.clone().step(event);
            if matches!(
                (&*cursor, &next),
                (HuddleCursor::Stopped { .. }, HuddleCursor::Resumed { .. })
            ) {
                resume = HuddleResume::Resumed;
            }
            *cursor = next;
        });
        self.reconcile_wake.wake();
        resume
    }

    /// The window the watcher last confirmed as a huddle's. The capture driver checks that the
    /// huddle id is the call it records before it starts video.
    pub fn window_seen(&self) -> HuddleWindowSeen {
        self.window
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the menu shows about huddle capture.
    pub fn notice(&self) -> HuddleNotice {
        match &*self.view.lock().unwrap_or_else(PoisonError::into_inner) {
            ReaderView::KeyUnreadable { path } => {
                HuddleNotice::KeyUnreadable { path: path.clone() }
            }
            ReaderView::Declined { .. } => HuddleNotice::Declined,
            ReaderView::CursorUnreadable => HuddleNotice::OutboxUnreadable,
            ReaderView::Starting
            | ReaderView::PermissionMissing
            | ReaderView::NoHuddle
            | ReaderView::Recording { .. } => HuddleNotice::Nothing,
        }
    }

    /// What the huddle the reader records wants for its audio. `None` with no huddle open, or a
    /// declined one.
    pub fn capture_wish(&self) -> Option<(HuddleId, CaptureWish)> {
        match &*self.view.lock().unwrap_or_else(PoisonError::into_inner) {
            ReaderView::Recording { huddle_id } => {
                // A Stop: the huddle goes on, and nothing more is recorded.
                let wish = if self.cursor.borrow().is_huddle_stopped(huddle_id) {
                    CaptureWish::Hold
                } else {
                    CaptureWish::Record
                };
                Some((huddle_id.clone(), wish))
            }
            ReaderView::Starting
            | ReaderView::PermissionMissing
            | ReaderView::KeyUnreadable { .. }
            | ReaderView::CursorUnreadable
            | ReaderView::NoHuddle
            | ReaderView::Declined { .. } => None,
        }
    }

    /// The huddle the menu offers Stop or Resume for: the one the reader records, or the one a
    /// Stop holds until that huddle ends, also while the reader shows no huddle (its permission
    /// check, a restart of the reader). The cursor's Stop ends only at the huddle's end.
    pub fn menu_wish(&self) -> Option<(HuddleId, CaptureWish)> {
        if let Some(recorded) = self.capture_wish() {
            return Some(recorded);
        }
        match self.cursor.borrow().stopped_huddle() {
            StoppedHuddle::Stopped { huddle_id } => Some((huddle_id, CaptureWish::Hold)),
            StoppedHuddle::NoStop => None,
        }
    }

    /// `auto_start_captions` is the user's setting, read before each poll, so a change reaches
    /// the next huddle with no restart.
    fn settings(&self, auto_start_captions: bool) -> WatchSettings {
        WatchSettings {
            read_captions: true,
            auto_start_captions,
            pause: self.pauses.pause_of_now(DeviceSource::SlackHuddle),
            stopped: self.cursor.borrow().stopped_huddle(),
        }
    }

    fn apply(&self, event: ReaderEvent) {
        let mut view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        let from = view.name();
        let is_no_window = event == ReaderEvent::NoWindowYet;
        let next = view.clone().step(event);
        if next != *view {
            self.reconcile_wake.wake();
        }
        *view = next;
        if from != view.name() {
            log_transition(from, view.name());
        }
        if is_no_window && *view == ReaderView::NoHuddle {
            tracing::info!("no huddle window");
        }
    }
}

fn log_transition(from: &'static str, to: &'static str) {
    tracing::info!(
        lifecycle.name = "huddle_reader",
        lifecycle.from = from,
        lifecycle.to = to,
        "huddle reader changed state"
    );
}

/// Loads the cursor, starts the reader and its helpers, and registers `HuddleControl`.
pub fn start(
    app: &AppHandle,
    outbox: Arc<Outbox>,
    pauses: Arc<DevicePauses>,
    reconcile_wake: ReconcileWake,
) -> Arc<HuddleControl> {
    let (messages, received) = mpsc::unbounded_channel();
    let control = Arc::new(HuddleControl {
        view: Mutex::new(ReaderView::Starting),
        window: Mutex::new(HuddleWindowSeen::Unseen),
        cursor: watch::Sender::new(HuddleCursor::Closed),
        pauses,
        messages,
        reconcile_wake,
    });
    app.manage(Arc::clone(&control));
    let held = Arc::clone(&control);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let server = || app.state::<DesktopState>().server();
        let loaded = cursor::load(&outbox, || {
            control.apply(ReaderEvent::CursorUnreadable);
        })
        .await;
        control.apply(ReaderEvent::CursorLoaded);
        // Both tasks subscribe after the loaded cursor is set, so neither stores it again.
        control.cursor.send_replace(loaded.clone());
        let newest_on_mac = control.cursor.subscribe();
        let newest = control.cursor.subscribe();
        let data_dir = app.state::<DesktopState>().dirs().data_dir().to_path_buf();
        let paths = WatchPaths {
            layout_override_dir: data_dir.join("huddle-layouts"),
            channel_keys: load_channel_keys(&control, &data_dir).await,
        };
        if !spawn_reader(&app, &control, paths, loaded.resume(), Arc::clone(&outbox)) {
            return;
        }
        let task = NoticeTask {
            app: app.clone(),
            call_lines: call_lines(&data_dir),
        };
        let notices = reader_notices::follow_notices(Arc::clone(&control), task, received);
        let cursor_on_mac = cursor::keep_on_mac(outbox, newest_on_mac);
        let cursor_on_server = cursor_on_server::store_newest(server, newest);
        tokio::join!(notices, cursor_on_mac, cursor_on_server);
    });
    held
}

/// Loads the channel secret, and while it cannot, tries again every `KEY_RETRY`. The menu shows
/// the unreadable file, so the user knows capture is off and what to fix.
async fn load_channel_keys(control: &HuddleControl, data_dir: &std::path::Path) -> ChannelKeys {
    let error = match channel_secret::load_or_create(data_dir) {
        Ok(keys) => return keys,
        Err(error) => error,
    };
    // The first failure is the fault; the retries only repeat it.
    note_key_unreadable(control, data_dir, &error);
    loop {
        tokio::time::sleep(KEY_RETRY).await;
        if let Ok(keys) = channel_secret::load_or_create(data_dir) {
            control.apply(ReaderEvent::KeyLoaded);
            return keys;
        }
    }
}

fn note_key_unreadable(
    control: &HuddleControl,
    data_dir: &std::path::Path,
    error: &channel_secret::ChannelSecretError,
) {
    tracing::error!(
        error.kind = "huddle.channel_secret_unavailable",
        exception.message = %error,
        "the huddle reader does not start without its channel secret"
    );
    control.apply(ReaderEvent::KeyUnreadable {
        path: channel_secret::secret_path(data_dir).display().to_string(),
    });
}

/// The huddle's detector lines carry the call id the capture's lines of the huddle carry, from
/// the same per-install key file.
fn call_lines(data_dir: &std::path::Path) -> Option<HuddleCallLines> {
    match CallLogKey::load_or_create(data_dir) {
        Ok(call_log_key) => Some(HuddleCallLines::new(call_log_key)),
        Err(error) => {
            tracing::error!(
                exception.message = %error,
                "no call log key, so the huddle logs no caption or health line"
            );
            None
        }
    }
}

fn spawn_reader(
    app: &AppHandle,
    control: &Arc<HuddleControl>,
    paths: WatchPaths,
    resume: Option<Resume>,
    outbox: Arc<Outbox>,
) -> bool {
    let messages = control.messages.clone();
    let reader = Arc::clone(control);
    let settings_app = app.clone();
    let started = lifefs_huddle_captions::spawn(
        paths,
        move || {
            let desktop = settings_app.state::<DesktopState>().settings();
            reader.settings(desktop.slack_auto_start_captions)
        },
        resume,
        lines::OutboxLines {
            outbox,
            cursor: control.cursor.subscribe(),
        },
        move |notice| {
            // The receiver closes only when the app quits.
            if let Some(message) = reader_notices::reader_message(notice) {
                messages.send(message).ok();
            }
        },
    );
    match started {
        Ok(Some(_)) => {
            let timer = control.messages.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(NO_WINDOW_AFTER).await;
                timer
                    .send(ReaderMessage::View(ReaderEvent::NoWindowYet))
                    .ok();
            });
            true
        }
        Ok(None) => false,
        Err(_) => {
            crate::log::error(
                "huddle.start_failed",
                "could not start the huddle reader thread",
            );
            false
        }
    }
}
