//! Runs the Slack huddle caption reader in the app while the `slack-huddle` source is not paused.
//! Its lines go into the outbox; its cursor goes to the server, and comes back as `resume` at the
//! next start (E6).

mod cursor;
mod lines;
mod reader_view;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::{HuddleId, Notice, ReaderState, WatchPaths, WatchSettings};
use lifefs_outbox::Outbox;
use serde::Deserialize;
use tauri::{AppHandle, Manager as _};
use tokio::sync::{mpsc, watch};

use crate::DesktopState;
use crate::server::{ServerClient, ServerError};
use cursor::HuddleCursor;
use reader_view::{ReaderEvent, ReaderView};

/// The example's wait before it says no huddle is open, kept for the same live check.
const NO_WINDOW_AFTER: Duration = Duration::from_secs(5);
const SWITCH_POLL: Duration = Duration::from_secs(10);
const CURSOR_LOAD_TRIES: u32 = 3;
const CURSOR_LOAD_PAUSE: Duration = Duration::from_secs(2);

/// Whether the user paused the source, as the server stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceSwitch {
    On,
    Paused,
}

/// What reaches the notice task, in the reader's order.
enum ReaderMessage {
    View(ReaderEvent),
    /// The outbox took lines; the reader stands here now.
    CursorMoved(Box<ReaderState>),
}

/// What the reader thread reads before each poll, and what the tray's Stop changes.
pub struct HuddleControl {
    view: Mutex<ReaderView>,
    switch: Mutex<SourceSwitch>,
    messages: mpsc::UnboundedSender<ReaderMessage>,
}

impl HuddleControl {
    /// The tray's Stop on a huddle call: the reader keeps reading but sends nothing more.
    pub fn stop(&self, session_id: String) {
        self.messages
            .send(ReaderMessage::View(ReaderEvent::StopRequested {
                session_id,
            }))
            .ok();
    }

    fn settings(&self) -> WatchSettings {
        let switch = *self.switch.lock().unwrap_or_else(PoisonError::into_inner);
        let view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        WatchSettings {
            read_captions: switch == SourceSwitch::On,
            auto_start_captions: true,
            is_recording_stopped: view.is_recording_stopped(),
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
pub fn start(app: &AppHandle, outbox: Arc<Outbox>) {
    let (messages, received) = mpsc::unbounded_channel();
    let control = Arc::new(HuddleControl {
        view: Mutex::new(ReaderView::Starting),
        switch: Mutex::new(SourceSwitch::On),
        messages,
    });
    app.manage(Arc::clone(&control));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let server = || app.state::<DesktopState>().server();
        let loaded = load_cursor(&server()).await;
        refresh_switch(&control, &server()).await;
        let (cursors, newest) = watch::channel(loaded.clone());
        let layouts = app
            .state::<DesktopState>()
            .dirs()
            .data_dir()
            .join("huddle-layouts");
        if !spawn_reader(&control, layouts, loaded.resume(), outbox) {
            return;
        }
        let notices = follow_notices(Arc::clone(&control), received, cursors);
        let cursor_writes = cursor::store_newest(server, newest);
        let switches = watch_switch(&control, server);
        tokio::join!(notices, cursor_writes, switches);
    });
}

async fn load_cursor(server: &ServerClient) -> HuddleCursor {
    for _ in 0..CURSOR_LOAD_TRIES {
        match cursor::load(server).await {
            Ok(stored) => return stored,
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
    layout_override_dir: std::path::PathBuf,
    resume: Option<ReaderState>,
    outbox: Arc<Outbox>,
) -> bool {
    let messages = control.messages.clone();
    let reader = Arc::clone(control);
    let started = lifefs_huddle_captions::spawn(
        WatchPaths {
            layout_override_dir,
        },
        move || reader.settings(),
        resume,
        lines::OutboxLines(outbox),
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
        Notice::HuddleWindowFound { .. } | Notice::CaptionsRead { .. } => return None,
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
        }
    }
}

async fn watch_switch(control: &HuddleControl, server: impl Fn() -> ServerClient) {
    loop {
        tokio::time::sleep(SWITCH_POLL).await;
        refresh_switch(control, &server()).await;
    }
}

/// One row of `GET /sources`. Only the state's name is read.
#[derive(Deserialize)]
struct ConnectionRow {
    source: SourceKind,
    status: ConnectionState,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum ConnectionState {
    NeedsAuth {},
    Healthy {},
    Degraded {},
    Paused {},
}

/// Keeps the last known switch when the server cannot answer, so an outage does not stop a huddle.
async fn refresh_switch(control: &HuddleControl, server: &ServerClient) {
    let rows = match source_connections(server).await {
        Ok(rows) => rows,
        Err(error) => {
            crate::log::debug(
                error.kind(),
                "could not read whether the huddle source is paused",
            );
            return;
        }
    };
    let is_paused = rows.iter().any(|row| {
        row.source == SourceKind::SlackHuddle && matches!(row.status, ConnectionState::Paused {})
    });
    let switch = if is_paused {
        SourceSwitch::Paused
    } else {
        SourceSwitch::On
    };
    *control
        .switch
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = switch;
}

async fn source_connections(server: &ServerClient) -> Result<Vec<ConnectionRow>, ServerError> {
    let response = ServerClient::send(server.request(reqwest::Method::GET, "/sources")?).await?;
    response.json().await.map_err(ServerError::Reply)
}
