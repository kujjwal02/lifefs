//! Runs the Slack huddle caption reader in the app. While the user has a huddle stopped or the
//! `slack-huddle` source paused, it sends the huddle's life but not its content (decision 54).
//! Its lines go into the outbox; its cursor goes to the server, and comes back as `resume` at the
//! next start (E6).

mod channel_secret;
mod cursor;
mod lines;
mod reader_view;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::{
    Capture, HuddleId, HuddleWindow, Notice, ReaderState, WatchPaths, WatchSettings,
};
use lifefs_outbox::Outbox;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, watch};

use crate::DesktopState;
use crate::capture::CaptureWish;
use crate::server::ServerClient;
use crate::source_switches::SourceSwitches;
use cursor::HuddleCursor;
use reader_view::{ReaderEvent, ReaderView};

/// The example's wait before it says no huddle is open, kept for the same live check.
const NO_WINDOW_AFTER: Duration = Duration::from_secs(5);
const CURSOR_LOAD_TRIES: u32 = 3;
const CURSOR_LOAD_PAUSE: Duration = Duration::from_secs(2);

/// What reaches the notice task, in the reader's order.
enum ReaderMessage {
    View(ReaderEvent),
    /// The outbox took lines; the reader stands here now.
    CursorMoved(Box<ReaderState>),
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

/// Whether the huddle reader can use its channel secret file. `Unreadable` means huddle capture
/// is off until the user fixes or removes the file at `path` and restarts lifefs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HuddleKey {
    Usable,
    Unreadable { path: String },
}

/// What the reader thread reads before each poll, and what the menu's Stop changes.
pub struct HuddleControl {
    view: Mutex<ReaderView>,
    window: Mutex<HuddleWindowSeen>,
    switches: Arc<SourceSwitches>,
    messages: mpsc::UnboundedSender<ReaderMessage>,
}

impl HuddleControl {
    /// The menu's Stop on a huddle call: the reader keeps reading but sends nothing more.
    pub fn stop(&self, session_id: String) {
        self.messages
            .send(ReaderMessage::View(ReaderEvent::StopRequested {
                session_id,
            }))
            .ok();
    }

    /// The window the watcher last confirmed as a huddle's. The capture driver checks that the
    /// huddle id is the call it records before it starts video.
    pub fn window_seen(&self) -> HuddleWindowSeen {
        self.window
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether capture is off because the channel secret file cannot be used.
    pub fn key_status(&self) -> HuddleKey {
        match &*self.view.lock().unwrap_or_else(PoisonError::into_inner) {
            ReaderView::KeyUnreadable { path } => HuddleKey::Unreadable { path: path.clone() },
            ReaderView::Starting
            | ReaderView::PermissionMissing
            | ReaderView::NoHuddle
            | ReaderView::Recording { .. }
            | ReaderView::Stopped { .. } => HuddleKey::Usable,
        }
    }

    /// What the huddle the reader follows wants for its audio. `None` with no huddle open.
    pub fn capture_wish(&self) -> Option<(HuddleId, CaptureWish)> {
        match &*self.view.lock().unwrap_or_else(PoisonError::into_inner) {
            ReaderView::Recording { huddle_id } => {
                let wish = if self.switches.is_paused(SourceKind::SlackHuddle) {
                    CaptureWish::Hold
                } else {
                    CaptureWish::Record
                };
                Some((huddle_id.clone(), wish))
            }
            // The tray's Stop: the huddle goes on, and nothing more of it is recorded.
            ReaderView::Stopped { huddle_id } => Some((huddle_id.clone(), CaptureWish::Hold)),
            ReaderView::Starting
            | ReaderView::PermissionMissing
            | ReaderView::KeyUnreadable { .. }
            | ReaderView::NoHuddle => None,
        }
    }

    fn settings(&self) -> WatchSettings {
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        let capture = if view.is_recording_stopped() {
            Capture::Stopped
        } else if self.switches.is_paused(SourceKind::SlackHuddle) {
            Capture::Paused
        } else {
            Capture::Recording
        };
        WatchSettings {
            read_captions: true,
            // A pause or a Stop touches nothing in Slack, so the reader presses no tab then.
            auto_start_captions: capture == Capture::Recording,
            capture,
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
    switches: Arc<SourceSwitches>,
) -> Arc<HuddleControl> {
    let (messages, received) = mpsc::unbounded_channel();
    let control = Arc::new(HuddleControl {
        view: Mutex::new(ReaderView::Starting),
        window: Mutex::new(HuddleWindowSeen::Unseen),
        switches,
        messages,
    });
    app.manage(Arc::clone(&control));
    let held = Arc::clone(&control);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let server = || app.state::<DesktopState>().server();
        let loaded = load_cursor(&server()).await;
        control.switches.refresh(&server()).await;
        let (cursors, newest) = watch::channel(loaded.clone());
        let data_dir = app.state::<DesktopState>().dirs().data_dir().to_path_buf();
        let channel_keys = match channel_secret::load_or_create(&data_dir) {
            Ok(keys) => keys,
            Err(error) => {
                tracing::error!(exception.message = %error, "no huddle channel secret");
                crate::log::error(
                    "huddle.channel_secret_unavailable",
                    "the huddle reader does not start without its channel secret",
                );
                // The menu shows this, so the user knows capture is off and what to fix.
                control.apply(ReaderEvent::KeyUnreadable {
                    path: channel_secret::secret_path(&data_dir).display().to_string(),
                });
                return;
            }
        };
        let paths = WatchPaths {
            layout_override_dir: data_dir.join("huddle-layouts"),
            channel_keys,
        };
        if !spawn_reader(&control, paths, loaded.resume(), outbox) {
            return;
        }
        let notices = follow_notices(Arc::clone(&control), received, cursors);
        let cursor_writes = cursor::store_newest(server, newest);
        tokio::join!(notices, cursor_writes);
    });
    held
}

/// Restart evidence (E6): whether the reader resumes a huddle, and from which seq.
fn log_cursor_read(stored: &HuddleCursor) {
    let last_seq = match stored {
        HuddleCursor::Open { reader } => Some(reader.last_seq),
        HuddleCursor::Closed => None,
    };
    tracing::info!(
        huddle.is_resumed = last_seq.is_some(),
        huddle.last_seq = last_seq,
        "read the huddle cursor from the server"
    );
}

async fn load_cursor(server: &ServerClient) -> HuddleCursor {
    for _ in 0..CURSOR_LOAD_TRIES {
        match cursor::load(server).await {
            Ok(stored) => {
                log_cursor_read(&stored);
                return stored;
            }
            Err(error) => crate::log::warn(error.kind(), "could not load the huddle cursor"),
        }
        tokio::time::sleep(CURSOR_LOAD_PAUSE).await;
    }
    // A huddle open before the restart then gets a new id; its call ends on the idle sweep.
    crate::log::warn(
        "huddle.cursor_missing",
        "the huddle reader starts without its stored cursor",
    );
    HuddleCursor::Closed
}

fn spawn_reader(
    control: &Arc<HuddleControl>,
    paths: WatchPaths,
    resume: Option<ReaderState>,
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
            switches: Arc::clone(&control.switches),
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

/// Applies events to the view and turns reader moves into cursors. An ended huddle's cursor is
/// `Closed`, and a late move of that huddle (its last lines drained after the end) keeps it so.
async fn follow_notices(
    control: Arc<HuddleControl>,
    mut received: mpsc::UnboundedReceiver<ReaderMessage>,
    cursors: watch::Sender<HuddleCursor>,
) {
    let mut ended: Vec<HuddleId> = Vec::new();
    while let Some(message) = received.recv().await {
        match message {
            ReaderMessage::CursorMoved(state) if ended.contains(&state.huddle_id) => {}
            ReaderMessage::CursorMoved(state) => {
                cursors.send_replace(HuddleCursor::Open { reader: *state });
            }
            ReaderMessage::View(event) => {
                if let ReaderEvent::HuddleEnded { huddle_id } = &event {
                    ended.push(huddle_id.clone());
                    cursors.send_replace(HuddleCursor::Closed);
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
