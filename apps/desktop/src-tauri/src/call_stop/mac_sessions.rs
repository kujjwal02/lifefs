//! The capture sessions on this Mac, for the menu: a Stop row for each one the server has not
//! listed (decision 118). They are read from the Mac alone, so a call that started while the
//! server was down still gets its Stop: the huddle the reader records or a Stop holds, and each
//! Meet session followed from the lines the native host wrote to the outbox, also with call
//! audio off. A session that the popup, the menu or another client stopped is listed as stopped:
//! it gets no Stop row, and a menu Stop of it stays resumable until the session ends.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::SourceKind;
use tauri::{AppHandle, Manager as _};

use crate::capture::{CaptureWish, MeetSessionReader};
use crate::huddle::HuddleControl;
use crate::tray::{self, Rebuild};

/// A new call gets its Stop row this soon, also with the server down.
const READ_EVERY: Duration = Duration::from_secs(2);

/// One capture session on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacSession {
    pub source: SourceKind,
    /// The session's id on the server: the Meet tab's session id, or the huddle id.
    pub session_id: String,
    /// The Meet title, or the meeting code when the tab read none. `None` for a huddle: the
    /// reader keeps no channel name.
    pub title: Option<String>,
    pub recording: MacRecording,
}

/// Whether a session on this Mac records now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MacRecording {
    Recording,
    Stopped,
}

impl MacRecording {
    const fn of(wish: CaptureWish) -> Self {
        match wish {
            CaptureWish::Record => Self::Recording,
            CaptureWish::Hold | CaptureWish::Ended => Self::Stopped,
        }
    }
}

/// Reads the sessions every `READ_EVERY` and shows them in the menu, until the app quits. Call
/// after the capture and the huddle reader started.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let sessions = recording_sessions(&app);
            tray::update(&app, Rebuild::WhenChanged, |state| {
                state.show_mac_sessions(sessions);
            });
            tokio::time::sleep(READ_EVERY).await;
        }
    });
}

fn recording_sessions(app: &AppHandle) -> Vec<MacSession> {
    let mut sessions = Vec::new();
    if let Some((huddle_id, wish)) = app
        .try_state::<Arc<HuddleControl>>()
        .and_then(|control| control.menu_wish())
    {
        sessions.push(MacSession {
            source: SourceKind::SlackHuddle,
            session_id: huddle_id.as_str().to_owned(),
            title: None,
            recording: MacRecording::of(wish),
        });
    }
    if let Some(reader) = app.try_state::<MeetSessionReader>() {
        sessions.extend(
            reader
                .live_sessions(Timestamp::now())
                .into_iter()
                .map(|session| MacSession {
                    source: SourceKind::Meet,
                    session_id: session.session_id,
                    title: Some(session.title),
                    recording: session.recording,
                }),
        );
    }
    sessions
}
