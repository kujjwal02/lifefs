//! The huddle reader's cursor, kept on the server as the `slack-huddle` connection's reader state
//! (`PUT` and `GET /sources/slack-huddle/reader-state`), so an app restart resumes the same
//! huddle (E6). The server stores the object as sent and never reads it.

use std::time::Duration;

use lifefs_core::{ClosedSet as _, SourceKind};
use lifefs_huddle_captions::ReaderState;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::server::{ServerClient, ServerError};

/// The wait after a stored cursor, so a talking huddle stores about one cursor per interval.
const STORE_INTERVAL: Duration = Duration::from_secs(2);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_mins(1);

/// Where the reader stands. `Closed` after a huddle ended, so the next start does not resume it
/// and send its `ended` line twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "huddle", rename_all = "snake_case", deny_unknown_fields)]
pub enum HuddleCursor {
    Open { reader: ReaderState },
    Closed,
}

impl HuddleCursor {
    #[must_use]
    pub fn resume(self) -> Option<ReaderState> {
        match self {
            Self::Open { reader } => Some(reader),
            Self::Closed => None,
        }
    }
}

fn reader_state_path() -> String {
    format!("/sources/{}/reader-state", SourceKind::SlackHuddle.as_str())
}

/// The stored cursor. `Closed` when none is stored, or when the stored one does not parse.
///
/// # Errors
///
/// `ServerError` when the server cannot answer.
pub async fn load(server: &ServerClient) -> Result<HuddleCursor, ServerError> {
    let request = server.request(reqwest::Method::GET, &reader_state_path())?;
    let stored: serde_json::Value = match ServerClient::send(request).await {
        Ok(response) => response.json().await.map_err(ServerError::Reply)?,
        Err(ServerError::Status(StatusCode::NOT_FOUND)) => return Ok(HuddleCursor::Closed),
        Err(error) => return Err(error),
    };
    Ok(serde_json::from_value(stored).unwrap_or_else(|_| {
        crate::log::warn(
            "huddle.cursor_unreadable",
            "the stored huddle cursor did not parse; starting fresh",
        );
        HuddleCursor::Closed
    }))
}

async fn store(server: &ServerClient, cursor: &HuddleCursor) -> Result<(), ServerError> {
    let request = server
        .request(reqwest::Method::PUT, &reader_state_path())?
        .json(cursor);
    ServerClient::send(request).await?;
    Ok(())
}

/// Stores the newest cursor until the app quits. A failed write keeps the newest value and tries
/// again, so a server outage loses no cursor while the app runs.
pub async fn store_newest(
    server: impl Fn() -> ServerClient,
    mut cursors: watch::Receiver<HuddleCursor>,
) {
    while cursors.changed().await.is_ok() {
        let mut retry = FIRST_RETRY;
        loop {
            let cursor = cursors.borrow_and_update().clone();
            match store(&server(), &cursor).await {
                Ok(()) => break,
                Err(error) => {
                    crate::log::warn(error.kind(), "could not store the huddle cursor");
                    tokio::time::sleep(retry).await;
                    retry = retry.saturating_mul(2).min(MAX_RETRY);
                }
            }
        }
        tokio::time::sleep(STORE_INTERVAL).await;
    }
}
