//! The menu's Stop. The server ends the call first (a user Stop always reaches the
//! server), then whatever captures the call on this Mac is told to stop. Stop is separate from
//! Pause: a pause only keeps new calls from starting, and Stop ends this call at once
//! (decision 72). A Stop from another client (`POST /calls/{id}/stop` or the MCP
//! `stop_recording` tool) reaches the Meet tab or the huddle reader through the capture's server
//! read instead: [`follow_server_end`]. Both paths end in [`relay_stop`], with the server's stop
//! time.

use std::sync::Arc;

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceKind};
use reqwest::StatusCode;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::capture::{ServerEndCause, SessionCapture};
use crate::huddle::HuddleControl;
use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{
    CallStatus, CallTransitionView, CallTransitionViewCause, CallTransitionViewTo,
};
use crate::uploads::SharedOutbox;

/// What Stop needs: the server's call, and the sessions on this Mac that capture it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTarget {
    pub call_id: String,
    pub source: SourceKind,
    pub session_ids: Vec<String>,
}

/// Whether the server's call is over after a Stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The server ended it now, or had already ended it.
    Ended,
    /// The server did not answer or refused, so the call goes on.
    StillLive,
}

/// Ends `target` on the server, then relays the stop to each of its sessions on this Mac: the
/// server's list at the stop, or the last poll's when the server had already ended the call
/// (409), so no tab keeps capturing. The relay carries the server's stop time, so the huddle
/// reader cuts at the Stop and not at the relay.
pub async fn stop(app: &AppHandle, target: &StopTarget) -> Stopped {
    let server = app.state::<DesktopState>().server();
    let (session_ids, stopped_at) = match stop_on_server(&server, &target.call_id).await {
        Ok(stopped) => stopped,
        Err(ServerError::Status(StatusCode::CONFLICT)) => {
            // Another client's Stop came first: its time is the Stop. Any other end leaves
            // this press as the Stop.
            let stopped_at = match end_of_call(&server, &target.call_id).await {
                Ok(Some(ServerEndRead {
                    cause: CallTransitionViewCause::UserStopped,
                    at,
                })) => at,
                Ok(Some(_) | None) => Timestamp::now(),
                Err(error) => {
                    crate::log::warn(
                        error.kind(),
                        "the ended call's end did not read, so the press time is the Stop",
                    );
                    Timestamp::now()
                }
            };
            (target.session_ids.clone(), stopped_at)
        }
        Err(error) => {
            crate::log::warn(
                error.kind(),
                "the server did not end the call, so Stop did nothing",
            );
            return Stopped::StillLive;
        }
    };
    let relay = Relay::of(target.source, StopOrigin::Menu, stopped_at);
    relay_stop(app, relay, session_ids).await;
    Stopped::Ended
}

/// Who sent the Stop the server stored.
#[derive(Debug, Clone, Copy)]
enum StopOrigin {
    /// This menu's Stop: a second press is a new Stop.
    Menu,
    /// Another client's Stop, which the capture's live read found. The menu may have relayed
    /// it already.
    OtherClient,
}

/// What a Stop asks of the sessions on this Mac, chosen by the call's source.
#[derive(Debug, Clone, Copy)]
enum Relay {
    /// A stop request in the outbox for each Meet tab.
    MeetTabs(Repeat),
    /// A stop of the huddle in the reader, from the server's stop time: lines and audio seen
    /// from then on are not sent.
    Huddle { stopped_at: Timestamp },
    /// Nothing on this Mac captures calendar or import calls, so the server's stop is the whole
    /// stop. No call has the audio source: audio joins the call Meet or the huddle opened.
    NotOnMac,
}

impl Relay {
    const fn of(source: SourceKind, origin: StopOrigin, stopped_at: Timestamp) -> Self {
        match source {
            SourceKind::Meet => Self::MeetTabs(match origin {
                StopOrigin::Menu => Repeat::Write,
                StopOrigin::OtherClient => Repeat::SkipWaiting,
            }),
            // The reader keeps the first Stop's time, so a second Stop changes nothing.
            SourceKind::SlackHuddle => Self::Huddle { stopped_at },
            SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
                Self::NotOnMac
            }
        }
    }
}

/// Tells each session of a call the server ended with a Stop to stop capturing.
async fn relay_stop(app: &AppHandle, relay: Relay, session_ids: Vec<String>) {
    match relay {
        Relay::MeetTabs(repeat) => {
            for session_id in session_ids {
                request_tab_stop(app, session_id, repeat).await;
            }
        }
        Relay::Huddle { stopped_at } => {
            let Some(control) = app.try_state::<Arc<HuddleControl>>() else {
                crate::log::warn(
                    "stop.huddle_reader_missing",
                    "the call ended, but the huddle reader is not running to stop",
                );
                return;
            };
            for session_id in session_ids {
                control.stop(&session_id, stopped_at);
            }
        }
        Relay::NotOnMac => {}
    }
}

/// `POST /calls/{id}/stop`: ends the call with `user_stopped`. Returns every session the call
/// held when it ended, which may include a tab that joined after the last poll, and the stop's
/// time. 409 when the call already ended.
async fn stop_on_server(
    server: &ServerClient,
    call_id: &str,
) -> Result<(Vec<String>, Timestamp), ServerError> {
    let path = format!("/calls/{call_id}/stop");
    let response = ServerClient::send(server.request(reqwest::Method::POST, &path)?).await?;
    let stopped: crate::server_replies::CallView =
        response.json().await.map_err(ServerError::Reply)?;
    let stopped_at = match stopped.status {
        CallStatus::Ended { ended_at, .. } => ended_at,
        // The stop reply always holds an ended call; this press is the Stop otherwise.
        CallStatus::Detected { .. } | CallStatus::Recording { .. } | CallStatus::Paused { .. } => {
            crate::log::warn(
                "stop.reply_not_ended",
                "the server's stop reply holds a live call, so the press time is the Stop",
            );
            Timestamp::now()
        }
    };
    Ok((stopped.session_ids, stopped_at))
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
            let relay = Relay::of(source, StopOrigin::OtherClient, at);
            relay_stop(app, relay, vec![session_id]).await;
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

/// `GET /calls/{id}/transitions`: the move that ended the call. `None` when no move ended it,
/// which a call the live read dropped has only after a server fault.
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
        .find(|transition| transition.to == CallTransitionViewTo::Ended)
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
    /// A server end that the menu's Stop may have relayed already.
    SkipWaiting,
}

/// Asks the Meet tab capturing `session_id` to stop: the native host reads the request from the
/// outbox and tells the extension.
async fn request_tab_stop(app: &AppHandle, session_id: String, repeat: Repeat) {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        crate::log::warn(
            "stop.outbox_missing",
            "the call ended, but the Meet tab keeps capturing: the outbox did not open",
        );
        return;
    };
    let written = on_outbox(&shared.outbox, move |outbox| match repeat {
        Repeat::Write => outbox.request_stop(&session_id),
        Repeat::SkipWaiting => match outbox.stop_requested_at(&session_id)? {
            Some(_) => Ok(()),
            None => outbox.request_stop(&session_id),
        },
    })
    .await;
    if written.is_none() {
        crate::log::warn(
            "stop.request_failed",
            "the call ended, but the Meet tab could not be told to stop",
        );
    }
}
