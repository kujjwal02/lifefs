//! The huddle reader's cursor, so an app restart resumes the same huddle (E6). The outbox on this
//! Mac holds the copy the reader starts from: a declined huddle is the Mac's judgement, and must
//! stay declined while the server is down. The app also sends each cursor to the server
//! ([`super::cursor_on_server`]).

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallAdmission, SourceKind};
use lifefs_huddle_captions::{HuddleId, ReaderState, Resume, StoppedHuddle};
use lifefs_outbox::Outbox;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::outbox_drain::on_outbox;

pub(super) const FIRST_RETRY: Duration = Duration::from_secs(5);
pub(super) const MAX_RETRY: Duration = Duration::from_mins(1);
const LOCAL_RETRY: Duration = Duration::from_secs(1);

/// Where the reader stands. `Closed` after a huddle ended, so the next start does not resume it
/// and send its `ended` line twice. `Stopped` holds a Stop (the menu's or another client's) until
/// the huddle ends, so a restart keeps it; content seen from `stopped_at`, the server's stop
/// time, on is not sent. `Resumed` follows the menu's Resume of that Stop: the huddle records
/// again, and content seen between `stopped_at` and `resumed_at` is still not sent (decision 104).
/// `earlier` keeps the stretches of each Stop and Resume before those, so a reader that lags
/// behind a second Stop still holds back what was seen in the first stretch.
/// `Declined` holds a huddle that started while `slack-huddle` was paused, so a restart keeps it
/// unrecorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "huddle", rename_all = "snake_case", deny_unknown_fields)]
pub enum HuddleCursor {
    Open {
        reader: ReaderState,
    },
    Stopped {
        reader: ReaderState,
        stopped_at: Timestamp,
        #[serde(default)]
        earlier: Vec<StopStretch>,
    },
    Resumed {
        reader: ReaderState,
        stopped_at: Timestamp,
        resumed_at: Timestamp,
        #[serde(default)]
        earlier: Vec<StopStretch>,
    },
    Declined {
        reader: ReaderState,
    },
    Closed,
}

/// One Stop of the huddle and the menu's Resume of it: content seen from `stopped_at` up to
/// `resumed_at` is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopStretch {
    stopped_at: Timestamp,
    resumed_at: Timestamp,
}

impl StopStretch {
    fn holds(self, seen_at: Timestamp) -> bool {
        self.stopped_at <= seen_at && seen_at < self.resumed_at
    }
}

/// What moves the cursor, in the order the reader and the menu gave it.
#[derive(Debug)]
pub enum CursorEvent {
    /// The outbox took lines; the reader stands here now.
    Moved(ReaderState),
    /// The reader declined the huddle `ReaderState` names.
    Declined(ReaderState),
    /// A Stop, for the call whose session id is the huddle id.
    StopRequested {
        huddle_id: HuddleId,
        at: Timestamp,
    },
    /// The menu's Resume of the Stop of the huddle `huddle_id`.
    ResumeRequested {
        huddle_id: HuddleId,
        at: Timestamp,
    },
    Ended,
}

impl HuddleCursor {
    /// The next cursor. A Stop applies only to the huddle the cursor names, and a move keeps the
    /// Stop while the reader is in the same huddle.
    #[must_use]
    pub fn step(self, event: CursorEvent) -> Self {
        match event {
            CursorEvent::Declined(reader) => Self::Declined { reader },
            CursorEvent::Moved(moved) => self.moved(moved),
            CursorEvent::StopRequested { huddle_id, at } => self.stop_requested(&huddle_id, at),
            CursorEvent::ResumeRequested { huddle_id, at } => self.resume_requested(&huddle_id, at),
            CursorEvent::Ended => Self::Closed,
        }
    }

    /// A move in the same huddle keeps the cursor's Stop, Resume or decline; another huddle
    /// opens fresh.
    fn moved(self, moved: ReaderState) -> Self {
        match self {
            // A declined huddle sends no lines, so a move names another huddle.
            Self::Declined { reader } if moved.huddle_id == reader.huddle_id => {
                Self::Declined { reader }
            }
            Self::Stopped {
                reader,
                stopped_at,
                earlier,
            } if moved.huddle_id == reader.huddle_id => Self::Stopped {
                reader: moved,
                stopped_at,
                earlier,
            },
            Self::Resumed {
                reader,
                stopped_at,
                resumed_at,
                earlier,
            } if moved.huddle_id == reader.huddle_id => Self::Resumed {
                reader: moved,
                stopped_at,
                resumed_at,
                earlier,
            },
            Self::Open { .. }
            | Self::Stopped { .. }
            | Self::Resumed { .. }
            | Self::Declined { .. }
            | Self::Closed => Self::Open { reader: moved },
        }
    }

    fn stop_requested(self, huddle_id: &HuddleId, at: Timestamp) -> Self {
        match self {
            Self::Open { reader } if reader.huddle_id == *huddle_id => Self::Stopped {
                reader,
                stopped_at: at,
                earlier: Vec::new(),
            },
            // A Stop after a Resume starts a new stretch and keeps the last one, which a reader
            // that lags may not have passed yet.
            Self::Resumed {
                reader,
                stopped_at,
                resumed_at,
                mut earlier,
            } if reader.huddle_id == *huddle_id => {
                earlier.push(StopStretch {
                    stopped_at,
                    resumed_at,
                });
                Self::Stopped {
                    reader,
                    stopped_at: at,
                    earlier,
                }
            }
            Self::Open { reader } | Self::Resumed { reader, .. } => Self::Open { reader },
            // The first Stop's time holds; a Stop with no huddle open has nothing to stop.
            // A declined huddle has no call to stop.
            cursor @ (Self::Stopped { .. } | Self::Declined { .. } | Self::Closed) => cursor,
        }
    }

    /// Only a stopped huddle resumes, and only from the Stop of the same huddle.
    fn resume_requested(self, huddle_id: &HuddleId, at: Timestamp) -> Self {
        match self {
            Self::Stopped {
                reader,
                stopped_at,
                earlier,
            } if reader.huddle_id == *huddle_id => Self::Resumed {
                reader,
                stopped_at,
                resumed_at: at.max(stopped_at),
                earlier,
            },
            cursor @ (Self::Open { .. }
            | Self::Stopped { .. }
            | Self::Resumed { .. }
            | Self::Declined { .. }
            | Self::Closed) => cursor,
        }
    }

    /// The huddle to continue after a restart, with the judgement made at its first sight.
    #[must_use]
    pub fn resume(self) -> Option<Resume> {
        match self {
            Self::Open { reader } | Self::Stopped { reader, .. } | Self::Resumed { reader, .. } => {
                Some(Resume {
                    reader,
                    admission: CallAdmission::Record,
                })
            }
            Self::Declined { reader } => Some(Resume {
                reader,
                admission: CallAdmission::Decline,
            }),
            Self::Closed => None,
        }
    }

    /// The huddle a Stop holds, for the reader's settings.
    #[must_use]
    pub fn stopped_huddle(&self) -> StoppedHuddle {
        match self {
            Self::Stopped { reader, .. } => StoppedHuddle::Stopped {
                huddle_id: reader.huddle_id.clone(),
            },
            Self::Open { .. } | Self::Resumed { .. } | Self::Declined { .. } | Self::Closed => {
                StoppedHuddle::NoStop
            }
        }
    }

    /// Whether content of `huddle_id` seen at `seen_at` came after the user's Stop of it.
    #[must_use]
    pub fn is_stopped_at(&self, huddle_id: &str, seen_at: Timestamp) -> bool {
        match self {
            Self::Stopped {
                reader,
                stopped_at,
                earlier,
            } => {
                reader.huddle_id.as_str() == huddle_id
                    && (seen_at >= *stopped_at
                        || earlier.iter().any(|stretch| stretch.holds(seen_at)))
            }
            Self::Resumed {
                reader,
                stopped_at,
                resumed_at,
                earlier,
            } => {
                let last = StopStretch {
                    stopped_at: *stopped_at,
                    resumed_at: *resumed_at,
                };
                reader.huddle_id.as_str() == huddle_id
                    && (last.holds(seen_at) || earlier.iter().any(|stretch| stretch.holds(seen_at)))
            }
            Self::Open { .. } | Self::Declined { .. } | Self::Closed => false,
        }
    }

    /// Whether the reader declined `huddle_id`, so none of its lines may reach the outbox.
    #[must_use]
    pub fn is_declined(&self, huddle_id: &str) -> bool {
        match self {
            Self::Declined { reader } => reader.huddle_id.as_str() == huddle_id,
            Self::Open { .. } | Self::Stopped { .. } | Self::Resumed { .. } | Self::Closed => false,
        }
    }

    #[must_use]
    pub fn is_huddle_stopped(&self, huddle_id: &HuddleId) -> bool {
        matches!(self, Self::Stopped { reader, .. } if reader.huddle_id == *huddle_id)
    }
}

/// The cursor the outbox holds, or `Closed` when it never stored one. A failed outbox read is
/// tried again until it works, so the reader never starts without a stored judgement: a broken
/// outbox takes no huddle line either.
/// `note_unreadable` runs once, at the first failed read, so the menu shows that capture is off.
pub async fn load(outbox: &Arc<Outbox>, note_unreadable: impl FnOnce()) -> HuddleCursor {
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
                log_cursor_read(&cursor);
                return cursor;
            }
            Some(None) => {
                let cursor = HuddleCursor::Closed;
                log_cursor_read(&cursor);
                return cursor;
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

/// Restart evidence (E6): whether the reader resumes a huddle, and from which seq.
fn log_cursor_read(stored: &HuddleCursor) {
    let last_seq = match stored {
        HuddleCursor::Open { reader }
        | HuddleCursor::Stopped { reader, .. }
        | HuddleCursor::Resumed { reader, .. }
        | HuddleCursor::Declined { reader } => Some(reader.last_seq),
        HuddleCursor::Closed => None,
    };
    tracing::info!(
        huddle.is_resumed = last_seq.is_some(),
        huddle.last_seq = last_seq,
        "read the huddle cursor from the outbox"
    );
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
