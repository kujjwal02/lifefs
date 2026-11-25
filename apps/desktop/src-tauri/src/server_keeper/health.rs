//! Whether the app's own server is up: an exit, or a `/health` reply.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager as _};

use super::ServerProcess;
use crate::DesktopState;
use crate::server::ServerError;
use crate::server_host::ServerHostEvent;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Which client asks `/health`.
#[derive(Clone, Copy)]
pub(super) enum Probe {
    /// A request with no token: the server writes the token files before it listens, so any
    /// reply, a 401 included, means it is up. No token file is read while it starts.
    Listening,
    /// The installed client, which the move into `Ready` made. `/health` with a token reaches
    /// the database, so a dead Postgres shows as a 503.
    Installed,
}

/// An exit, or whether the server answers `/health`.
pub(super) async fn check(
    app: &AppHandle,
    process: &ServerProcess,
    probe: Probe,
) -> ServerHostEvent {
    if let Some(exited) = process.exited_at() {
        return exited;
    }
    let state = app.state::<DesktopState>();
    let is_answered = match probe {
        Probe::Listening => is_listening(state.address().base_url.clone()).await,
        Probe::Installed => is_serving(&state.server().health().await),
    };
    let at = Instant::now();
    if is_answered {
        ServerHostEvent::Answered { at }
    } else {
        ServerHostEvent::Unanswered { at }
    }
}

async fn is_listening(base_url: url::Url) -> bool {
    let Ok(health_url) = base_url.join("/health") else {
        return false;
    };
    let Ok(http) = reqwest::Client::builder().timeout(PROBE_TIMEOUT).build() else {
        return false;
    };
    // A 5xx is a server that answers but cannot serve.
    matches!(http.get(health_url).send().await, Ok(reply) if !reply.status().is_server_error())
}

/// A server error or no reply means the server cannot serve. A refused or missing token is the
/// app's problem, not a reason to kill the server; the menu names it.
fn is_serving(health: &Result<(), ServerError>) -> bool {
    match health {
        Ok(())
        | Err(
            ServerError::Refused(_)
            | ServerError::Reply(_)
            | ServerError::NoToken
            | ServerError::TokenFileExposed,
        ) => true,
        Err(ServerError::Status(status)) => !status.is_server_error(),
        Err(ServerError::Transport(_)) => false,
    }
}
