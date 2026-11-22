//! The menu's Stop. The server ends the call first (a user Stop always reaches the
//! server), then whatever captures the call on this Mac is told to stop. Stop is separate from
//! Pause: a pause only keeps new calls from starting, and Stop ends this call at once
//! (decision 72). A Stop from another client (`POST /calls/{id}/stop` or the MCP
//! `stop_recording` tool) reaches the Meet tab or the huddle reader through the capture's server
//! read instead: [`follow_server_end`]. Both paths end in [`relay_stop`].

use std::sync::Arc;

use lifefs_core::{ClosedSet as _, SourceKind};
use reqwest::StatusCode;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::huddle::HuddleControl;
use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError};
use crate::server_replies::{CallTransitionView, CallTransitionViewCause, CallTransitionViewTo};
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
/// (409), so no tab keeps capturing.
pub async fn stop(app: &AppHandle, target: &StopTarget) -> Stopped {
    let server = app.state::<DesktopState>().server();
    let session_ids = match stop_on_server(&server, &target.call_id).await {
        Ok(session_ids) => session_ids,
        Err(ServerError::Status(StatusCode::CONFLICT)) => target.session_ids.clone(),
        Err(error) => {
            crate::log::warn(
                error.kind(),
                "the server did not end the call, so Stop did nothing",
            );
            return Stopped::StillLive;
        }
    };
    relay_stop(app, target.source, session_ids, Repeat::Write).await;
    Stopped::Ended
}

/// Tells each session of a call the server ended with a Stop to stop capturing: a stop request
/// in the outbox for a Meet tab, or a stop of the huddle in the reader. `repeat` decides only for
/// Meet: the huddle reader keeps the first Stop's time by itself.
async fn relay_stop(app: &AppHandle, source: SourceKind, session_ids: Vec<String>, repeat: Repeat) {
    match source {
        SourceKind::Meet => {
            for session_id in session_ids {
                request_tab_stop(app, session_id, repeat).await;
            }
        }
        SourceKind::SlackHuddle => {
            let Some(control) = app.try_state::<Arc<HuddleControl>>() else {
                crate::log::warn(
                    "stop.huddle_reader_missing",
                    "the call ended, but the huddle reader is not running to stop",
                );
                return;
            };
            // The reader keeps the first Stop's time, so a second Stop changes nothing.
            for session_id in session_ids {
                control.stop(&session_id);
            }
        }
        // Nothing on this Mac captures calendar or import calls, so the server's stop is the whole
        // stop. No call has the audio source: audio joins the call Meet or the huddle opened.
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {}
    }
}

/// `POST /calls/{id}/stop`: ends the call with `user_stopped`. Returns every session the call
/// held when it ended, which may include a tab that joined after the last poll. 409 when the
/// call already ended.
async fn stop_on_server(server: &ServerClient, call_id: &str) -> Result<Vec<String>, ServerError> {
    let path = format!("/calls/{call_id}/stop");
    let response = ServerClient::send(server.request(reqwest::Method::POST, &path)?).await?;
    let stopped: crate::server_replies::CallView =
        response.json().await.map_err(ServerError::Reply)?;
    Ok(stopped.session_ids)
}

/// Relays a Stop that another client sent: the server ended `call_id` while the session
/// `session_id` of `source` still captured on this Mac. Only a `user_stopped` end stops it, as
/// the menu's Stop does. Any other end (a split, a sibling's leave, the idle sweep) leaves it
/// alone, since its next lines join or open a call. The menu's own Stop relayed already, so a
/// waiting stop request is not written again.
pub async fn follow_server_end(
    app: &AppHandle,
    source: SourceKind,
    call_id: &str,
    session_id: String,
) {
    let server = app.state::<DesktopState>().server();
    match end_cause(&server, call_id).await {
        Ok(Some(cause)) if stops_session(cause) => {
            tracing::info!(
                source.kind = source.as_str(),
                "another client stopped a call that captures on this Mac"
            );
            relay_stop(app, source, vec![session_id], Repeat::SkipWaiting).await;
        }
        Ok(Some(_) | None) => {}
        Err(error) => crate::log::warn(
            error.kind(),
            "a call ended on the server and its end did not read; its capture goes on",
        ),
    }
}

/// Whether a call end with `cause` asks its sessions to stop. Only a user's Stop does.
const fn stops_session(cause: CallTransitionViewCause) -> bool {
    match cause {
        CallTransitionViewCause::UserStopped => true,
        CallTransitionViewCause::Heard
        | CallTransitionViewCause::PauseRequested
        | CallTransitionViewCause::ResumeRequested
        | CallTransitionViewCause::SourceEnded
        | CallTransitionViewCause::IdleChecked
        | CallTransitionViewCause::Rejoined
        | CallTransitionViewCause::SessionStartedAfterSilence
        | CallTransitionViewCause::NextMeetingSplit => false,
    }
}

/// `GET /calls/{id}/transitions`: the cause of the move that ended the call. `None` when no
/// move ended it, which a call the live read dropped has only after a server fault.
async fn end_cause(
    server: &ServerClient,
    call_id: &str,
) -> Result<Option<CallTransitionViewCause>, ServerError> {
    let path = format!("/calls/{call_id}/transitions");
    let response = ServerClient::send(server.request(reqwest::Method::GET, &path)?).await?;
    let transitions: Vec<CallTransitionView> = response.json().await.map_err(ServerError::Reply)?;
    Ok(transitions
        .iter()
        .rev()
        .find(|transition| transition.to == CallTransitionViewTo::Ended)
        .map(|transition| transition.cause))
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
