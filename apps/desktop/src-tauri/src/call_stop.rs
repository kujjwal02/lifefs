//! The menu's Stop. The server ends the call first (a user Stop always reaches the
//! server), then whatever captures the call on this Mac is told to stop. Stop is separate from
//! Pause: a pause only keeps new calls from starting, and Stop ends this call at once
//! (decision 72).

use std::sync::Arc;

use lifefs_core::SourceKind;
use reqwest::StatusCode;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::huddle::HuddleControl;
use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError};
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
    match target.source {
        SourceKind::Meet => {
            for session_id in session_ids {
                request_tab_stop(app, session_id).await;
            }
        }
        SourceKind::SlackHuddle => {
            let Some(control) = app.try_state::<Arc<HuddleControl>>() else {
                crate::log::warn(
                    "stop.huddle_reader_missing",
                    "the call ended, but the huddle reader is not running to stop",
                );
                return Stopped::Ended;
            };
            for session_id in session_ids {
                control.stop(&session_id);
            }
        }
        // Nothing on this Mac captures calendar or import calls, so the server's stop is the whole
        // stop. No call has the audio source: audio joins the call Meet or the huddle opened.
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {}
    }
    Stopped::Ended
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

/// Asks the Meet tab capturing `session_id` to stop: the native host reads the request from the
/// outbox and tells the extension.
async fn request_tab_stop(app: &AppHandle, session_id: String) {
    let Some(shared) = app.try_state::<SharedOutbox>() else {
        crate::log::warn(
            "stop.outbox_missing",
            "the call ended, but the Meet tab keeps capturing: the outbox did not open",
        );
        return;
    };
    let written = on_outbox(&shared.outbox, move |outbox| {
        outbox.request_stop(&session_id)
    })
    .await;
    if written.is_none() {
        crate::log::warn(
            "stop.request_failed",
            "the call ended, but the Meet tab could not be told to stop",
        );
    }
}
