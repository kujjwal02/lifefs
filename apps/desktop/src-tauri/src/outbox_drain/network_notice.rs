//! "Waiting for the network": one notification when the server stays out of reach while rows
//! wait to upload. A short blip, such as the app's own server restarting, ends within the first
//! backoffs, so the notice waits for a few failures in a row. Later failures of the same wait
//! stay quiet; the next wait after a batch that went through notifies again.

use tauri::AppHandle;

use super::{BackoffCause, Drain};
use crate::notifications::{self, CAPTURE_ALERT_ID, NoteAlert};

/// Failed batches in a row before the notice. The backoff waits 1 s and 2 s between them, plus
/// each request's own timeout.
const NOTICE_AT_FAILURES: u32 = 3;

/// Posts the notice when `next` is the batch that makes the wait long enough.
pub(super) fn follow(app: &AppHandle, next: Drain) {
    match next {
        Drain::BackingOff {
            failures: NOTICE_AT_FAILURES,
            cause: BackoffCause::ServerDown,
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
        title: "Waiting for the network".to_owned(),
        body: "The server cannot be reached. Recorded calls wait on this Mac and upload when it \
               answers."
            .to_owned(),
        click_target: CAPTURE_ALERT_ID.to_owned(),
    }
}
