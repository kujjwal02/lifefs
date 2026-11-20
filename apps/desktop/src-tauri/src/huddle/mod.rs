//! Runs the Slack huddle caption reader in the app. While the user has a huddle stopped, it sends
//! the huddle's life but not its content. A huddle that starts while `slack-huddle` is paused is
//! declined and sends nothing (decision 72). Its lines and its cursor go into the outbox, and the
//! cursor comes back as `resume` at the next start (E6).

mod channel_secret;
mod cursor;
mod lines;
mod reader_view;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_huddle_captions::{
    ChannelKeys, HuddleId, HuddleWindow, Notice, ReaderState, Resume, WatchPaths, WatchSettings,
};
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{Notify, mpsc, watch};

use crate::DesktopState;
use crate::capture::CaptureWish;
use crate::device_pauses::{DevicePauses, DeviceSource};
use cursor::{CursorEvent, CursorOrigin, HuddleCursor};
use reader_view::{ReaderEvent, ReaderView};

/// The example's wait before it says no huddle is open, kept for the same live check.
const NO_WINDOW_AFTER: Duration = Duration::from_secs(5);

/// What reaches the notice task, in the reader's order.
enum ReaderMessage {
    View(ReaderEvent),
    /// The outbox took lines; the reader stands here now.
    CursorMoved(Box<ReaderState>),
    /// The open huddle started while `slack-huddle` was paused, so nothing of it is recorded.
    Declined(Box<ReaderState>),
    /// The huddle content showed in this window. Video records it.
    WindowFound {
        huddle_id: HuddleId,
        window: HuddleWindow,
    },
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
/// off until the user fixes or removes the channel secret file at `path`; the next status poll
/// loads it. `Declined` means the open huddle started while Slack huddles was paused.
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

/// What the reader thread reads before each poll, and what the menu's Stop changes.
pub struct HuddleControl {
    view: Mutex<ReaderView>,
    window: Mutex<HuddleWindowSeen>,
    /// The newest cursor, with the menu's Stop in it. The outbox and the server store it.
    cursor: watch::Sender<HuddleCursor>,
    /// Wakes the start task to load an unreadable channel secret again.
    key_retry: Notify,
    pauses: Arc<DevicePauses>,
    messages: mpsc::UnboundedSender<ReaderMessage>,
}

impl HuddleControl {
    /// The menu's Stop on a huddle call: the reader keeps reading but sends nothing more.
    /// The cursor steps here, not on the notice task, so no line seen after the Stop's time
    /// passes the outbox gate while the step waits in a queue.
    pub fn stop(&self, session_id: String) {
        let event = CursorEvent::StopRequested {
            session_id,
            at: Timestamp::now(),
        };
        self.cursor
            .send_modify(|cursor| *cursor = cursor.clone().step(event));
        if !matches!(*self.cursor.borrow(), HuddleCursor::Stopped { .. }) {
            tracing::info!("the menu stopped a huddle the reader no longer follows");
        }
    }

    /// The window the watcher last confirmed as a huddle's. The capture driver checks that the
    /// huddle id is the call it records before it starts video.
    pub fn window_seen(&self) -> HuddleWindowSeen {
        self.window
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the menu shows about huddle capture. The menu polls this, so each poll also tries
    /// an unusable channel secret file again: a fixed file needs no restart.
    pub fn notice(&self) -> HuddleNotice {
        match &*self.view.lock().unwrap_or_else(PoisonError::into_inner) {
            ReaderView::KeyUnreadable { path } => {
                self.key_retry.notify_one();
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
                // The menu's Stop: the huddle goes on, and nothing more is recorded.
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

    fn settings(&self) -> WatchSettings {
        WatchSettings {
            read_captions: true,
            auto_start_captions: true,
            pause: self.pauses.pause_of_now(DeviceSource::SlackHuddle),
            stopped: self.cursor.borrow().stopped_huddle(),
        }
    }

    fn apply(&self, event: ReaderEvent) {
        let mut view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        let from = view.name();
        let is_no_window = event == ReaderEvent::NoWindowYet;
        *view = view.clone().step(event);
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
) -> Arc<HuddleControl> {
    let (messages, received) = mpsc::unbounded_channel();
    let control = Arc::new(HuddleControl {
        view: Mutex::new(ReaderView::Starting),
        window: Mutex::new(HuddleWindowSeen::Unseen),
        cursor: watch::Sender::new(HuddleCursor::Closed),
        key_retry: Notify::new(),
        pauses,
        messages,
    });
    app.manage(Arc::clone(&control));
    let held = Arc::clone(&control);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let server = || app.state::<DesktopState>().server();
        let (loaded, origin) = cursor::load(&outbox, &server(), || {
            control.apply(ReaderEvent::CursorUnreadable);
        })
        .await;
        control.apply(ReaderEvent::CursorLoaded);
        // A cursor read from the server goes into the outbox at once, so the outbox task
        // subscribes before it is set; one read from the outbox is not written back. The server
        // task subscribes after, so it does not store the loaded cursor again.
        let early_on_mac = match origin {
            CursorOrigin::Server => Some(control.cursor.subscribe()),
            CursorOrigin::Outbox => None,
        };
        control.cursor.send_replace(loaded.clone());
        let newest_on_mac = early_on_mac.unwrap_or_else(|| control.cursor.subscribe());
        let newest = control.cursor.subscribe();
        let data_dir = app.state::<DesktopState>().dirs().data_dir().to_path_buf();
        let paths = WatchPaths {
            layout_override_dir: data_dir.join("huddle-layouts"),
            channel_keys: load_channel_keys(&control, &data_dir).await,
        };
        if !spawn_reader(
            &control,
            paths,
            loaded.resume(
                origin,
                &control.pauses.pause_of_now(DeviceSource::SlackHuddle),
            ),
            Arc::clone(&outbox),
        ) {
            return;
        }
        let notices = follow_notices(Arc::clone(&control), received);
        let cursor_on_mac = cursor::keep_on_mac(outbox, newest_on_mac);
        let cursor_on_server = cursor::store_newest(server, newest);
        tokio::join!(notices, cursor_on_mac, cursor_on_server);
    });
    held
}

/// Loads the channel secret, and while it cannot, waits for the menu's next status poll to try
/// again. The menu shows the unreadable file, so the user knows capture is off and what to fix.
async fn load_channel_keys(control: &HuddleControl, data_dir: &std::path::Path) -> ChannelKeys {
    let mut failures: u32 = 0;
    loop {
        match channel_secret::load_or_create(data_dir) {
            Ok(keys) => {
                if failures > 0 {
                    control.apply(ReaderEvent::KeyLoaded);
                }
                return keys;
            }
            // The first failure is the fault; the retries on each menu poll only repeat it.
            Err(error) if failures == 0 => note_key_unreadable(control, data_dir, &error),
            Err(_) => {}
        }
        failures = failures.saturating_add(1);
        control.key_retry.notified().await;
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

fn spawn_reader(
    control: &Arc<HuddleControl>,
    paths: WatchPaths,
    resume: Option<Resume>,
    outbox: Arc<Outbox>,
) -> bool {
    let messages = control.messages.clone();
    let reader = Arc::clone(control);
    let started = lifefs_huddle_captions::spawn(
        paths,
        move || reader.settings(),
        resume,
        lines::OutboxLines {
            outbox,
            cursor: control.cursor.subscribe(),
        },
        move |notice| {
            // The receiver closes only when the app quits.
            if let Some(message) = reader_message(notice) {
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

/// The notices the app acts on. The rest are logged here, on the reader thread.
fn reader_message(notice: Notice) -> Option<ReaderMessage> {
    let event = match notice {
        Notice::StateAdvanced(state) => return Some(ReaderMessage::CursorMoved(Box::new(state))),
        Notice::HuddleDeclined { reader } => {
            return Some(ReaderMessage::Declined(Box::new(reader)));
        }
        Notice::PermissionMissing => ReaderEvent::PermissionMissing,
        Notice::PermissionGranted => ReaderEvent::PermissionGranted,
        Notice::HuddleStarted { huddle_id, .. } => ReaderEvent::HuddleStarted { huddle_id },
        Notice::HuddleEnded { huddle_id, .. } => ReaderEvent::HuddleEnded { huddle_id },
        Notice::Health { state, .. } => {
            tracing::info!(
                huddle.health = format!("{state:?}"),
                "huddle health changed"
            );
            return None;
        }
        Notice::OutboxRefused { .. } => {
            crate::log::error(
                "huddle.outbox_refused",
                "the outbox refused a huddle line; the reader keeps it",
            );
            return None;
        }
        Notice::Problem { .. } => {
            crate::log::warn(
                "huddle.layout_invalid",
                "a huddle layout profile is invalid",
            );
            return None;
        }
        Notice::HuddleWindowFound { huddle_id, window } => {
            return Some(ReaderMessage::WindowFound { huddle_id, window });
        }
        Notice::CaptionsRead { .. } => return None,
    };
    Some(ReaderMessage::View(event))
}

/// Applies events to the view and the cursor. An ended huddle's cursor is `Closed`, and a late
/// move of that huddle (its last lines drained after the end) keeps it so.
async fn follow_notices(
    control: Arc<HuddleControl>,
    mut received: mpsc::UnboundedReceiver<ReaderMessage>,
) {
    let step_cursor = |event: CursorEvent| {
        control
            .cursor
            .send_modify(|cursor| *cursor = cursor.clone().step(event));
    };
    let mut ended: Vec<HuddleId> = Vec::new();
    while let Some(message) = received.recv().await {
        match message {
            ReaderMessage::CursorMoved(state) if ended.contains(&state.huddle_id) => {}
            ReaderMessage::CursorMoved(state) => step_cursor(CursorEvent::Moved(*state)),
            ReaderMessage::Declined(state) => {
                control.apply(ReaderEvent::HuddleDeclined {
                    huddle_id: state.huddle_id.clone(),
                });
                step_cursor(CursorEvent::Declined(*state));
            }
            ReaderMessage::View(event) => {
                if let ReaderEvent::HuddleEnded { huddle_id } = &event {
                    ended.push(huddle_id.clone());
                    step_cursor(CursorEvent::Ended);
                }
                control.apply(event);
            }
            ReaderMessage::WindowFound { huddle_id, window } => {
                *control
                    .window
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) =
                    HuddleWindowSeen::Seen { huddle_id, window };
            }
        }
    }
}
