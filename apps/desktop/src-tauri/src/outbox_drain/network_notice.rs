//! "Waiting for the server": one notification when the server stays out of reach while rows
//! wait to upload. A short blip, such as the app's own server restarting, ends within the first
//! backoffs, so the notice waits for a few server-down failures in one wait. An outbox failure
//! in the wait does not count toward them. Later failures of the same wait stay quiet; the next
//! wait after a batch that went through notifies again.

use tauri::AppHandle;

use super::{BackoffCause, Drain};
use crate::notifications::{self, CAPTURE_ALERT_ID, NoteAlert};

/// Server-down batches in one wait before the notice. The backoff waits at least 1 s and 2 s
/// between them, plus each request's own timeout.
const NOTICE_AT_SERVER_DOWN: u32 = 3;

/// Posts the notice when `next` is the batch that makes the wait long enough.
pub(super) fn follow(app: &AppHandle, next: Drain) {
    match next {
        Drain::BackingOff {
            server_down: NOTICE_AT_SERVER_DOWN,
            cause: BackoffCause::ServerDown,
            ..
        } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                notifications::send(&app, alert()).await.ok();
            });
        }
        Drain::BackingOff {
            cause: BackoffCause::ServerDown | BackoffCause::OutboxFailed,
            ..
        }
        | Drain::Draining
        | Drain::Idle
        | Drain::Paused { .. } => {}
    }
}

fn alert() -> NoteAlert {
    NoteAlert {
        // A server that answers with its database down is down too, so the words do not blame
        // the network.
        title: "Waiting for the server".to_owned(),
        body: "The server is not answering. What lifefs recorded waits on this Mac and uploads \
               when the server answers."
            .to_owned(),
        click_target: CAPTURE_ALERT_ID.to_owned(),
    }
}
