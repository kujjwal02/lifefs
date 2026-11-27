//! The menu's Stop. The Mac stops first, at the press: whatever captures the call here is told to
//! stop, then the server is asked to end the call at the press time. A server that is down or
//! slow delays only its record of the Stop ([`owed_stops`]), never the stop on this Mac, and the
//! owner is told which happened ([`notice`]). Stop is separate from Pause: a pause only keeps
//! new calls from starting, and Stop ends this call at once (decision 72). A Stop from another
//! client (`POST /calls/{id}/stop` or the MCP `stop_recording` tool) reaches the Meet tab or the
//! huddle reader through the capture's server read instead: [`follow_server_end`]. Both paths end
//! in [`relay_stop`], which cuts the capture's audio at the Stop and then stops each session.
//!
//! The Stop's instant (decision 104): the menu's Stop is the press, on the Mac's clock, the
//! clock the capture's samples and lines carry. A Stop from another client has no Mac instant,
//! so it is the server's stop time; a Mac clock behind the server's keeps that much audio after
//! the Stop, and one ahead cuts that much before it.

pub mod mac_sessions;
mod notice;
pub mod owed_stops;
mod resume;
pub mod server_stop;

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceKind};
use lifefs_native_host::carries_content;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::capture::{CaptureDriver, ServerEndCause, SessionCapture};
use crate::huddle::HuddleControl;
use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{CallTransitionView, CallTransitionViewCause, CallTransitionViewTo};
use crate::uploads::SharedOutbox;
use notice::ServerHeard;

pub use resume::{ResumePress, resume};

/// How long the Stop's notice waits for the server, so the owner hears of the stop on this Mac
/// at once even when the server is slow.
const NOTICE_WAIT: Duration = Duration::from_secs(2);

/// A live call of the server's read, and the sessions on this Mac that capture it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTarget {
    pub call_id: String,
    pub source: SourceKind,
    pub session_ids: Vec<String>,
}

/// What a menu Stop names on the server: a call it listed, or a capture session on this Mac it
/// has not listed, such as a call that started while it was down (decision 118).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "named", rename_all = "snake_case", deny_unknown_fields)]
pub enum StopKey {
    Call { call_id: String },
    Session { session_id: String },
}

/// One press of a Stop row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopPress {
    pub key: StopKey,
    pub source: SourceKind,
    /// The sessions on this Mac the Stop stops at the press.
    pub session_ids: Vec<String>,
    /// The call's title, for the notice and the menu row only.
    pub title: Option<String>,
}

impl StopPress {
    /// A Stop of a call the server listed.
    #[must_use]
    pub fn of_call(target: &StopTarget, title: Option<String>) -> Self {
        Self {
            key: StopKey::Call {
                call_id: target.call_id.clone(),
            },
            source: target.source,
            session_ids: target.session_ids.clone(),
            title,
        }
    }
}

impl StopKey {
    /// The menu item id part that names the call or the session of `source`.
    #[must_use]
    pub fn menu_name(&self, source: SourceKind) -> String {
        match self {
            Self::Call { call_id } => format!("call:{call_id}"),
            Self::Session { session_id } => format!("session:{}:{session_id}", source.as_str()),
        }
    }

    /// Whether this Stop names the live call `target`, or one of its sessions.
    #[must_use]
    pub fn names(&self, target: &StopTarget) -> bool {
        match self {
            Self::Call { call_id } => *call_id == target.call_id,
            Self::Session { session_id } => target.session_ids.contains(session_id),
        }
    }
}

/// Whether every capture of the call on this Mac was told to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacStop {
    Stopped,
    /// A session or the audio cut could not be reached; the log names which.
    Partly,
}

/// Stops `target` on this Mac at the press, then asks the server to end the call at the press
/// time, and tells the owner what happened. The server's reply may name sessions the last live
/// read missed (a tab that joined since, or one a split moved into the next meeting); they stop
/// from the press too. A server that does not answer gets the Stop at its next answered read.
pub async fn stop(app: &AppHandle, press: StopPress) {
    let pressed_at = Timestamp::now();
    let mac = relay_stop(
        app,
        press.source,
        Repeat::Write,
        pressed_at,
        press.session_ids.clone(),
    )
    .await;
    let (key, source, title) = (press.key.clone(), press.source, press.title.clone());
    owed_stops::owe(app, press, pressed_at);
    // The delivery runs on, so a slow server still gets the Stop; the notice waits for it only
    // briefly.
    let delivery = tauri::async_runtime::spawn({
        let app = app.clone();
        async move { owed_stops::deliver(&app).await }
    });
    let server = match tokio::time::timeout(NOTICE_WAIT, delivery).await {
        Ok(Ok(tried)) => tried
            .get(&key)
            .copied()
            .map_or(ServerHeard::NotYet, ServerHeard::Tried),
        Ok(Err(_)) | Err(_) => ServerHeard::NotYet,
    };
    let alert = notice::of_stop(title.as_deref(), source, mac, server);
    // The submission logs its own failure; the menu row says the same.
    crate::notifications::send(app, alert).await.ok();
}

/// Cuts the audio each session of a stopped call captured after `stopped_at`, then tells each to
/// stop capturing from `stopped_at`: a stop request in the outbox for each Meet tab, or a stop of
/// the huddle in the reader, so lines and audio seen from then on are not sent. The reader keeps
/// the first Stop's time, so a second Stop changes nothing there. A Meet line captured after the
/// press that the host stored before the stop request is dropped by the request's write, unless
/// the drainer is already sending it. Nothing on this Mac captures
/// calendar or import calls, so the server's stop is the whole stop; audio joins the call Meet or
/// the huddle opened. The cut is held first, so the pause the stop causes runs it.
async fn relay_stop(
    app: &AppHandle,
    source: SourceKind,
    repeat: Repeat,
    stopped_at: Timestamp,
    session_ids: Vec<String>,
) -> MacStop {
    let cut = cut_captures(app, source, session_ids.clone(), stopped_at).await;
    let told = match source {
        SourceKind::Meet => {
            let mut told = MacStop::Stopped;
            for session_id in session_ids {
                told = told.and(request_tab_stop(app, session_id, repeat, stopped_at).await);
            }
            told
        }
        SourceKind::SlackHuddle => {
            let Some(control) = app.try_state::<Arc<HuddleControl>>() else {
                crate::log::warn(
                    "stop.huddle_reader_missing",
                    "the call ended, but the huddle reader is not running to stop",
                );
                return MacStop::Partly;
            };
            for session_id in session_ids {
                control.stop(&session_id, stopped_at);
            }
            MacStop::Stopped
        }
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            MacStop::Stopped
        }
    };
    cut.and(told)
}

impl MacStop {
    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Stopped, Self::Stopped) => Self::Stopped,
            (Self::Stopped, Self::Partly) | (Self::Partly, Self::Stopped | Self::Partly) => {
                Self::Partly
            }
        }
    }
}

/// Ends the captures' audio of `session_ids` at `cut_at` on the capture driver's thread pool.
async fn cut_captures(
    app: &AppHandle,
    source: SourceKind,
    session_ids: Vec<String>,
    cut_at: Timestamp,
) -> MacStop {
    let Some(driver) = app.try_state::<Arc<CaptureDriver>>() else {
        // No driver means no call audio on this Mac, so there is nothing to cut.
        return MacStop::Stopped;
    };
    let driver = Arc::clone(&driver);
    let cut = tauri::async_runtime::spawn_blocking(move || {
        driver.cut_at_stop(source, &session_ids, cut_at);
    })
    .await;
    if cut.is_err() {
        crate::log::error(
            "stop.cut_panicked",
            "the Stop's audio cut panicked; audio after the Stop may stay on this Mac",
        );
        return MacStop::Partly;
    }
    MacStop::Stopped
}

/// Reads why the server ended `call_id`, which a session of `source` on this Mac followed, and
/// relays a Stop from another client: only a `user_stopped` end stops the session, as the
/// menu's Stop does, and only while `capture` says it still captures. Any other end (a split, a
/// sibling's leave, the idle sweep) leaves it alone, since its next lines join or open a call.
/// The menu's own Stop relayed already, so a waiting stop request is not written again. Returns
/// the cause for the capture's view of the session.
pub async fn follow_server_end(
    app: &AppHandle,
    source: SourceKind,
    call_id: &str,
    session_id: String,
    capture: SessionCapture,
) -> ServerEndCause {
    let server = app.state::<DesktopState>().server();
    let end = match end_of_call(&server, call_id).await {
        Ok(end) => end,
        Err(error) => {
            crate::log::warn(
                error.kind(),
                "a call ended on the server and its end did not read; its audio is held",
            );
            return ServerEndCause::Unread;
        }
    };
    let Some(ServerEndRead { cause, at }) = end else {
        return ServerEndCause::Unread;
    };
    let end_cause = ServerEndCause::of(cause);
    match (end_cause, capture) {
        (ServerEndCause::UserStopped, SessionCapture::Capturing) => {
            tracing::info!(
                source.kind = source.as_str(),
                "another client stopped a call that captures on this Mac"
            );
            // Another client's Stop: its owner hears of it there, so the result only logs.
            relay_stop(app, source, Repeat::SkipWaiting, at, vec![session_id]).await;
        }
        (ServerEndCause::UserStopped, SessionCapture::StoppedOnMac)
        | (ServerEndCause::NotStopped | ServerEndCause::Unread, _) => {}
    }
    end_cause
}

/// The move that ended a call: its cause and its time on the server's clock.
struct ServerEndRead {
    cause: CallTransitionViewCause,
    at: Timestamp,
}

/// `GET /calls/{id}/transitions`: the move that ended the call. A split of an ended call moves
/// it from `ended` to `ended` without ending it, so it is skipped. `None` when no move ended
/// it, which a call the live read dropped has only after a server fault.
async fn end_of_call(
    server: &ServerClient,
    call_id: &str,
) -> Result<Option<ServerEndRead>, ServerError> {
    let path = format!("/calls/{call_id}/transitions");
    let response = ServerClient::send(server.request(reqwest::Method::GET, &path)?).await?;
    let transitions: Vec<CallTransitionView> = response.json().await.map_err(ServerError::Reply)?;
    Ok(transitions
        .iter()
        .rev()
        .find(|transition| {
            transition.to == CallTransitionViewTo::Ended
                && transition.cause != CallTransitionViewCause::NextMeetingSplit
        })
        .map(|transition| ServerEndRead {
            cause: transition.cause,
            at: transition.at,
        }))
}

/// Whether a stop request is written when one for the session waits in the outbox already.
#[derive(Debug, Clone, Copy)]
enum Repeat {
    /// The menu's Stop: a second press is a new Stop, with its own request id.
    Write,
    /// Another client's Stop, which the capture's live read found. The menu may have relayed
    /// it already.
    SkipWaiting,
}

/// Asks the Meet tab capturing `session_id` to stop from `stopped_at`: the native host reads the
/// request from the outbox, tells the extension, and refuses content captured from that instant.
async fn request_tab_stop(
    app: &AppHandle,
    session_id: String,
    repeat: Repeat,
    stopped_at: Timestamp,
) -> MacStop {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        crate::log::warn(
            "stop.outbox_missing",
            "the call ended, but the Meet tab keeps capturing: the outbox did not open",
        );
        return MacStop::Partly;
    };
    let written = on_outbox(&shared.outbox, move |outbox| match repeat {
        Repeat::Write => outbox.request_stop(&session_id, stopped_at, carries_content),
        Repeat::SkipWaiting => match outbox.stop_requested_at(&session_id)? {
            Some(_) => Ok(()),
            None => outbox.request_stop(&session_id, stopped_at, carries_content),
        },
    })
    .await;
    if written.is_none() {
        crate::log::warn(
            "stop.request_failed",
            "the call ended, but the Meet tab could not be told to stop",
        );
        return MacStop::Partly;
    }
    MacStop::Stopped
}
