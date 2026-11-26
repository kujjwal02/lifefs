//! The server's copy of the huddle cursor: the `slack-huddle` connection's reader state
//! (`PUT /sources/slack-huddle/reader-state`), which keeps that connection listed in Sources
//! (decision 82). The app never reads it back; the outbox holds the copy the reader starts from.

use std::time::Duration;

use lifefs_core::{ClosedSet as _, SourceKind};
use tokio::sync::watch;

use super::cursor::{FIRST_RETRY, HuddleCursor, MAX_RETRY};
use crate::server::{ServerClient, ServerError};

/// The wait after a stored cursor, so a talking huddle stores about one cursor per interval.
const STORE_INTERVAL: Duration = Duration::from_secs(2);

fn reader_state_path() -> String {
    format!("/sources/{}/reader-state", SourceKind::SlackHuddle.as_str())
}

async fn store(server: &ServerClient, cursor: &HuddleCursor) -> Result<(), ServerError> {
    let request = server
        .request(reqwest::Method::PUT, &reader_state_path())?
        .json(cursor);
    ServerClient::send(request).await?;
    Ok(())
}

/// Sends the newest cursor to the server until the app quits. A failed write keeps the newest
/// value and tries again, so a server outage loses no cursor while the app runs. Moves are stored
/// every `STORE_INTERVAL` at most, but a Stop goes out at once, so a quit soon after it keeps the
/// Stop.
pub async fn store_newest(
    server: impl Fn() -> ServerClient,
    mut cursors: watch::Receiver<HuddleCursor>,
) {
    // A change seen while the interval runs, which the next store takes without a wait.
    let mut is_change_waiting = false;
    loop {
        if !is_change_waiting && cursors.changed().await.is_err() {
            return;
        }
        is_change_waiting = false;
        let stored = store_with_retry(&server, &mut cursors).await;
        let interval = tokio::time::sleep(STORE_INTERVAL);
        tokio::pin!(interval);
        loop {
            tokio::select! {
                () = &mut interval => break,
                changed = cursors.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    is_change_waiting = true;
                    if cursors.borrow_and_update().stopped_huddle() != stored.stopped_huddle() {
                        break;
                    }
                }
            }
        }
    }
}

/// Stores the newest cursor, trying again until the server takes it. Returns what it stored.
async fn store_with_retry(
    server: &impl Fn() -> ServerClient,
    cursors: &mut watch::Receiver<HuddleCursor>,
) -> HuddleCursor {
    let mut retry = FIRST_RETRY;
    loop {
        let cursor = cursors.borrow_and_update().clone();
        match store(&server(), &cursor).await {
            Ok(()) => return cursor,
            Err(error) => {
                crate::log::warn(error.kind(), "could not store the huddle cursor");
                tokio::time::sleep(retry).await;
                retry = retry.saturating_mul(2).min(MAX_RETRY);
            }
        }
    }
}
