//! Click requests (decision 91): a Meet tab's video waits for the user to invoke the extension,
//! so the host asks the desktop to press the extension's shortcut. The host writes and removes
//! them, the desktop reads them and records each press. Both are different processes on the same
//! file. A request lives from the capture's `needs_click` to its next state, so a later refusal
//! of the same session is a new request with its own presses.

use jiff::Timestamp;
use rusqlite::params;

use crate::{Outbox, OutboxError};

/// Requests older than this belong to a capture whose host died before it saw the next state.
/// The next request prunes them. The desktop presses only for a recent request, so a stale row
/// costs no press.
const KEPT_REQUEST_MS: i64 = 24 * 60 * 60 * 1000;

/// The presses the desktop made for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickPresses {
    None,
    Pressed { count: u32, last_at: Timestamp },
}

/// One Meet session whose tab video needs an invocation of the extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickRequest {
    pub session_id: String,
    /// The browser that started the host, which is where the press goes.
    pub browser_pid: u32,
    /// When the capture first reported `needs_click`. A repeat of the same wait keeps it.
    pub requested_at: Timestamp,
    pub presses: ClickPresses,
}

impl Outbox {
    /// Records that the tab video of `session_id` waits for a click. A request the session
    /// already has keeps its presses, since the extension repeats its state after a reconnect,
    /// and takes the new browser pid, since a restarted browser starts a new host.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn request_click(&self, session_id: &str, browser_pid: u32) -> Result<(), OutboxError> {
        let now_ms = Timestamp::now().as_millisecond();
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO click_requests (session_id, browser_pid, requested_at_ms)
                 VALUES (?1, ?2, ?3) ON CONFLICT (session_id) DO UPDATE SET browser_pid = excluded.browser_pid",
                params![session_id, browser_pid, now_ms],
            )?;
            transaction.execute(
                "DELETE FROM click_requests WHERE requested_at_ms < ?1",
                params![now_ms - KEPT_REQUEST_MS],
            )?;
            Ok(())
        })
    }

    /// Removes the request of `session_id`: its capture started, stopped or failed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn settle_click(&self, session_id: &str) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "DELETE FROM click_requests WHERE session_id = ?1",
                params![session_id],
            )?;
            Ok(())
        })
    }

    /// Every open request, oldest first.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptClickRequest` for a row this build cannot read.
    pub fn click_requests(&self) -> Result<Vec<ClickRequest>, OutboxError> {
        self.read(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT session_id, browser_pid, requested_at_ms, presses, last_pressed_at_ms
                 FROM click_requests ORDER BY requested_at_ms, session_id",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|(session_id, pid, requested_ms, count, last_ms)| {
                    let corrupt = || OutboxError::CorruptClickRequest {
                        session_id: session_id.clone(),
                    };
                    let browser_pid = u32::try_from(pid).map_err(|_| corrupt())?;
                    let requested_at =
                        Timestamp::from_millisecond(requested_ms).map_err(|_| corrupt())?;
                    let presses = match last_ms {
                        None => ClickPresses::None,
                        Some(ms) => ClickPresses::Pressed {
                            count: u32::try_from(count).map_err(|_| corrupt())?,
                            last_at: Timestamp::from_millisecond(ms).map_err(|_| corrupt())?,
                        },
                    };
                    Ok(ClickRequest {
                        session_id,
                        browser_pid,
                        requested_at,
                        presses,
                    })
                })
                .collect()
        })
    }

    /// Records a press for the request of `session_id`. A request the host removed meanwhile
    /// stays removed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn note_click_press(&self, session_id: &str, at: Timestamp) -> Result<(), OutboxError> {
        self.write(|transaction| {
            transaction.execute(
                "UPDATE click_requests SET presses = presses + 1, last_pressed_at_ms = ?2
                 WHERE session_id = ?1",
                params![session_id, at.as_millisecond()],
            )?;
            Ok(())
        })
    }
}
