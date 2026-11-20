//! The huddle reader's cursor, so an app restart resumes the same huddle (E6). The outbox on this
//! Mac holds the copy the reader starts from: a declined huddle is the Mac's judgement, and must
//! stay declined while the server is down. The server keeps a copy as the `slack-huddle`
//! connection's reader state (`PUT /sources/slack-huddle/reader-state`), which keeps that
//! connection listed; the app reads it back only when the outbox never stored a cursor, the
//! first start after an upgrade.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallAdmission, ClosedSet as _, SourceKind, SourcePause};
use lifefs_huddle_captions::{HuddleId, ReaderState, Resume, StoppedHuddle};
use lifefs_outbox::Outbox;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::outbox_drain::on_outbox;
use crate::server::{ServerClient, ServerError};

/// The wait after a stored cursor, so a talking huddle stores about one cursor per interval.
const STORE_INTERVAL: Duration = Duration::from_secs(2);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_mins(1);
const LOAD_TRIES: u32 = 3;
const LOAD_PAUSE: Duration = Duration::from_secs(2);
const LOCAL_RETRY: Duration = Duration::from_secs(1);

/// Where the reader stands. `Closed` after a huddle ended, so the next start does not resume it
/// and send its `ended` line twice. `Stopped` holds a menu Stop until the huddle ends, so a
/// restart keeps it; content seen from `stopped_at` on is not sent. `Declined` holds a huddle
/// that started while `slack-huddle` was paused, so a restart keeps it unrecorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "huddle", rename_all = "snake_case", deny_unknown_fields)]
pub enum HuddleCursor {
    Open {
        reader: ReaderState,
    },
    Stopped {
        reader: ReaderState,
        stopped_at: Timestamp,
    },
    Declined {
        reader: ReaderState,
    },
    Closed,
}

/// What moves the cursor, in the order the reader and the menu gave it.
#[derive(Debug)]
pub enum CursorEvent {
    /// The outbox took lines; the reader stands here now.
    Moved(ReaderState),
    /// The reader declined the huddle `ReaderState` names.
    Declined(ReaderState),
    /// The menu's Stop, for the call whose session id is the huddle id.
    StopRequested {
        session_id: String,
        at: Timestamp,
    },
    Ended,
}

impl HuddleCursor {
    /// The next cursor. A Stop applies only to the huddle the cursor names, and a move keeps the
    /// Stop while the reader is in the same huddle.
    #[must_use]
    pub fn step(self, event: CursorEvent) -> Self {
        match (self, event) {
            (
                Self::Open { .. } | Self::Stopped { .. } | Self::Declined { .. } | Self::Closed,
                CursorEvent::Declined(reader),
            ) => Self::Declined { reader },
            // A declined huddle sends no lines, so a move names another huddle.
            (Self::Declined { reader }, CursorEvent::Moved(moved)) => {
                if moved.huddle_id == reader.huddle_id {
                    Self::Declined { reader }
                } else {
                    Self::Open { reader: moved }
                }
            }
            (Self::Stopped { reader, stopped_at }, CursorEvent::Moved(moved)) => {
                if moved.huddle_id == reader.huddle_id {
                    Self::Stopped {
                        reader: moved,
                        stopped_at,
                    }
                } else {
                    Self::Open { reader: moved }
                }
            }
            (Self::Open { .. } | Self::Closed, CursorEvent::Moved(moved)) => {
                Self::Open { reader: moved }
            }
            (Self::Open { reader }, CursorEvent::StopRequested { session_id, at }) => {
                if reader.huddle_id.as_str() == session_id {
                    Self::Stopped {
                        reader,
                        stopped_at: at,
                    }
                } else {
                    Self::Open { reader }
                }
            }
            // The first Stop's time holds; a Stop with no huddle open has nothing to stop.
            // A declined huddle has no call to stop.
            (
                cursor @ (Self::Stopped { .. } | Self::Declined { .. } | Self::Closed),
                CursorEvent::StopRequested { .. },
            ) => cursor,
            (
                Self::Open { .. } | Self::Stopped { .. } | Self::Declined { .. } | Self::Closed,
                CursorEvent::Ended,
            ) => Self::Closed,
        }
    }

    /// The huddle to continue after a restart, with its admission. A cursor from the outbox
    /// keeps the judgement this build made at first sight. A cursor an earlier build stored on
    /// the server never judged its huddle, so a recorded one is judged here by the start its id
    /// holds, and one that started while `pause` held stays unrecorded.
    #[must_use]
    pub fn resume(self, origin: CursorOrigin, pause: &SourcePause) -> Option<Resume> {
        match (self, origin) {
            (Self::Open { reader } | Self::Stopped { reader, .. }, CursorOrigin::Outbox) => {
                Some(Resume {
                    reader,
                    admission: CallAdmission::Record,
                })
            }
            (Self::Open { reader } | Self::Stopped { reader, .. }, CursorOrigin::Server) => {
                let admission = reader.huddle_id.admission(pause);
                Some(Resume { reader, admission })
            }
            (Self::Declined { reader }, CursorOrigin::Outbox | CursorOrigin::Server) => {
                Some(Resume {
                    reader,
                    admission: CallAdmission::Decline,
                })
            }
            (Self::Closed, CursorOrigin::Outbox | CursorOrigin::Server) => None,
        }
    }

    /// The huddle a menu Stop holds, for the reader's settings.
    #[must_use]
    pub fn stopped_huddle(&self) -> StoppedHuddle {
        match self {
            Self::Stopped { reader, .. } => StoppedHuddle::Stopped {
                huddle_id: reader.huddle_id.clone(),
            },
            Self::Open { .. } | Self::Declined { .. } | Self::Closed => StoppedHuddle::NoStop,
        }
    }

    /// Whether content of `huddle_id` seen at `seen_at` came after the user's Stop of it.
    #[must_use]
    pub fn is_stopped_at(&self, huddle_id: &str, seen_at: Timestamp) -> bool {
        match self {
            Self::Stopped { reader, stopped_at } => {
                reader.huddle_id.as_str() == huddle_id && seen_at >= *stopped_at
            }
            Self::Open { .. } | Self::Declined { .. } | Self::Closed => false,
        }
    }

    #[must_use]
    pub fn is_huddle_stopped(&self, huddle_id: &HuddleId) -> bool {
        matches!(self, Self::Stopped { reader, .. } if reader.huddle_id == *huddle_id)
    }
}

fn reader_state_path() -> String {
    format!("/sources/{}/reader-state", SourceKind::SlackHuddle.as_str())
}

/// Where the loaded cursor came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorOrigin {
    /// This build stored it, with its judgement.
    Outbox,
    /// The outbox never stored one, the first start after an upgrade: the earlier build's copy,
    /// or `Closed`.
    Server,
}

/// The cursor the outbox holds, or the server's when the outbox never stored one. A failed
/// outbox read is tried again until it works, so the reader never starts without a stored
/// judgement: a broken outbox takes no huddle line either.
/// `note_unreadable` runs once, at the first failed read, so the menu shows that capture is off.
pub async fn load(
    outbox: &Arc<Outbox>,
    server: &ServerClient,
    note_unreadable: impl FnOnce(),
) -> (HuddleCursor, CursorOrigin) {
    let mut retry = FIRST_RETRY;
    let mut note_unreadable = Some(note_unreadable);
    loop {
        let stored = on_outbox(outbox, |outbox| {
            outbox.reader_state(SourceKind::SlackHuddle)
        })
        .await;
        match stored {
            Some(Some(stored)) => {
                let cursor = parse(stored);
                log_cursor_read(&cursor, "read the huddle cursor from the outbox");
                return (cursor, CursorOrigin::Outbox);
            }
            Some(None) => {
                return (
                    load_from_server_with_retries(server).await,
                    CursorOrigin::Server,
                );
            }
            None => {
                // Logged once: the retries repeat the same fault.
                if let Some(note) = note_unreadable.take() {
                    crate::log::error(
                        "huddle.cursor_unreadable",
                        "could not read the huddle cursor from the outbox; the reader waits",
                    );
                    note();
                }
                tokio::time::sleep(retry).await;
                retry = retry.saturating_mul(2).min(MAX_RETRY);
            }
        }
    }
}

fn parse(stored: serde_json::Value) -> HuddleCursor {
    serde_json::from_value(stored).unwrap_or_else(|_| {
        crate::log::warn(
            "huddle.cursor_unreadable",
            "the stored huddle cursor did not parse; starting fresh",
        );
        HuddleCursor::Closed
    })
}

/// The server's copy. `Closed` when none is stored, or when the stored one does not parse.
///
/// # Errors
///
/// `ServerError` when the server cannot answer.
async fn load_from_server(server: &ServerClient) -> Result<HuddleCursor, ServerError> {
    let request = server.request(reqwest::Method::GET, &reader_state_path())?;
    let stored: serde_json::Value = match ServerClient::send(request).await {
        Ok(response) => response.json().await.map_err(ServerError::Reply)?,
        Err(ServerError::Status(StatusCode::NOT_FOUND)) => return Ok(HuddleCursor::Closed),
        Err(error) => return Err(error),
    };
    Ok(parse(stored))
}

/// Restart evidence (E6): whether the reader resumes a huddle, and from which seq.
fn log_cursor_read(stored: &HuddleCursor, message: &'static str) {
    let last_seq = match stored {
        HuddleCursor::Open { reader }
        | HuddleCursor::Stopped { reader, .. }
        | HuddleCursor::Declined { reader } => Some(reader.last_seq),
        HuddleCursor::Closed => None,
    };
    tracing::info!(
        huddle.is_resumed = last_seq.is_some(),
        huddle.last_seq = last_seq,
        "{message}"
    );
}

/// The server's copy, after a few tries. `Closed` when the server never answers.
async fn load_from_server_with_retries(server: &ServerClient) -> HuddleCursor {
    for _ in 0..LOAD_TRIES {
        match load_from_server(server).await {
            Ok(stored) => {
                log_cursor_read(&stored, "read the huddle cursor from the server");
                return stored;
            }
            Err(error) => crate::log::warn(error.kind(), "could not load the huddle cursor"),
        }
        tokio::time::sleep(LOAD_PAUSE).await;
    }
    // A huddle open before the upgrade then gets a new id; its call ends on the idle sweep.
    crate::log::warn(
        "huddle.cursor_missing",
        "the huddle reader starts without its stored cursor",
    );
    HuddleCursor::Closed
}

/// Writes each new cursor to the outbox at once, until the app quits. A failed write keeps the
/// newest value and tries again, backing off.
pub async fn keep_on_mac(outbox: Arc<Outbox>, mut cursors: watch::Receiver<HuddleCursor>) {
    while cursors.changed().await.is_ok() {
        let mut retry = LOCAL_RETRY;
        loop {
            let cursor = cursors.borrow_and_update().clone();
            let Ok(stored) = serde_json::to_value(&cursor) else {
                // A cursor holds only strings, numbers and timestamps, so this does not happen.
                break;
            };
            let is_kept = on_outbox(&outbox, move |outbox| {
                outbox.put_reader_state(SourceKind::SlackHuddle, &stored)
            })
            .await
            .is_some();
            if is_kept {
                break;
            }
            // Logged once per change: the retries repeat the same fault.
            if retry == LOCAL_RETRY {
                crate::log::error(
                    "huddle.cursor_write_failed",
                    "could not store the huddle cursor in the outbox",
                );
            }
            tokio::time::sleep(retry).await;
            retry = retry.saturating_mul(2).min(MAX_RETRY);
        }
    }
}

async fn store(server: &ServerClient, cursor: &HuddleCursor) -> Result<(), ServerError> {
    let request = server
        .request(reqwest::Method::PUT, &reader_state_path())?
        .json(cursor);
    ServerClient::send(request).await?;
    Ok(())
}

/// Sends the newest cursor to the server until the app quits. A failed write keeps the newest
/// value and tries again, so a server outage loses no cursor while the app runs. Moves are stored every
/// `STORE_INTERVAL` at most, but a Stop goes out at once, so a quit soon after it keeps the Stop.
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
