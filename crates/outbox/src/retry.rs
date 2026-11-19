//! Rows that go back to `Pending`: one row the server failed on, which holds the rest of its
//! session, and refused rows the user sends again. A refused row (`RowFault`) never holds its
//! session: it is `Rejected`, and the rows behind it drain. The outbox alone keeps a session's rows in
//! order: `claim_batch` skips rows behind a waiting row, and `defer` takes back the rows of the
//! same session that were claimed behind it.

use jiff::Timestamp;
use rusqlite::params;

use crate::entry::{OutboxEvent, RowFault};
use crate::row_state::{ids_in_state, set_state};
use crate::{Outbox, OutboxError, OutboxId};

/// A session whose oldest waiting row failed on a working server and waits for its retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckSession {
    pub source: lifefs_core::SourceKind,
    /// Rows of the session waiting, the failed one included.
    pub waiting_rows: u64,
    /// When the oldest waiting row was enqueued.
    pub waiting_since: Timestamp,
}

/// The rows the server refused for good with one fault, for the tray.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedRows {
    pub fault: RowFault,
    pub rows: u64,
    /// When the oldest of them was enqueued.
    pub since: Timestamp,
}

impl Outbox {
    /// Gives one row back after its own upload failed while the server worked. It counts the
    /// failure and waits until `retry_at`. Returns the rows of its session claimed in the same
    /// batch behind it, now `Pending` again: the caller must not upload them. Other sessions
    /// go on.
    ///
    /// # Errors
    ///
    /// As `mark_sent`.
    pub fn defer(&self, id: OutboxId, retry_at: Timestamp) -> Result<Vec<OutboxId>, OutboxError> {
        self.write(|transaction| {
            set_state(transaction, id, OutboxEvent::TransportFailed)?;
            transaction.execute(
                "UPDATE outbox SET failed_attempts = failed_attempts + 1, due_at_ms = ?2
                 WHERE id = ?1",
                params![id.as_row(), retry_at.as_millisecond()],
            )?;
            let mut statement = transaction.prepare(
                "SELECT later.id FROM outbox AS later JOIN outbox AS failed ON failed.id = ?1
                 WHERE later.source = failed.source AND later.stream_key = failed.stream_key
                   AND later.id > failed.id AND later.state = 'sending'
                 ORDER BY later.id",
            )?;
            let taken_back = statement
                .query_map(params![id.as_row()], |row| row.get::<_, i64>(0))?
                .map(|row| row.map(OutboxId::from_row))
                .collect::<Result<Vec<_>, _>>()?;
            for later in &taken_back {
                set_state(transaction, *later, OutboxEvent::TransportFailed)?;
            }
            Ok(taken_back)
        })
    }

    /// The sessions held behind a row that failed on a working server, oldest first, so the tray
    /// can show them. A row only a server outage held back is not stuck.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptRow` for a row it cannot read.
    pub fn stuck_sessions(&self) -> Result<Vec<StuckSession>, OutboxError> {
        self.write(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT waiting.id, waiting.source, waiting.stream_key, waiting.enqueued_at
                 FROM outbox AS waiting
                 WHERE waiting.state = 'pending' AND EXISTS (
                     SELECT 1 FROM outbox AS failed
                     WHERE failed.source = waiting.source
                       AND failed.stream_key = waiting.stream_key
                       AND failed.state = 'pending' AND failed.failed_attempts > 0
                       AND failed.id <= waiting.id)
                 ORDER BY waiting.id",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut sessions: Vec<(String, String, StuckSession)> = Vec::new();
            for (id, source, stream_key, enqueued_at) in rows {
                if let Some((_, _, session)) = sessions
                    .iter_mut()
                    .find(|(known_source, key, _)| *known_source == source && *key == stream_key)
                {
                    session.waiting_rows += 1;
                    continue;
                }
                let corrupt = |field, reason: String| OutboxError::CorruptRow {
                    id: OutboxId::from_row(id),
                    field,
                    reason,
                };
                let session = StuckSession {
                    source: source
                        .parse::<lifefs_core::SourceKind>()
                        .map_err(|error| corrupt("source", error.to_string()))?,
                    waiting_rows: 1,
                    waiting_since: enqueued_at
                        .parse::<Timestamp>()
                        .map_err(|error| corrupt("enqueued_at", error.to_string()))?,
                };
                sessions.push((source, stream_key, session));
            }
            Ok(sessions
                .into_iter()
                .map(|(_, _, session)| session)
                .collect())
        })
    }

    /// The refused rows by fault, the fault with the oldest row first. They stay until the user
    /// sends them again.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptRow` for a row it cannot read.
    pub fn refused_rows(&self) -> Result<Vec<RefusedRows>, OutboxError> {
        self.write(|transaction| {
            let mut statement = transaction.prepare(
                "SELECT MIN(id), reject_reason, COUNT(*), MIN(enqueued_at) FROM outbox
                 WHERE state = 'rejected' GROUP BY reject_reason ORDER BY MIN(id)",
            )?;
            let groups = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            groups
                .into_iter()
                .map(|(oldest_id, fault, rows, enqueued_at)| {
                    let corrupt = |field, reason: String| OutboxError::CorruptRow {
                        id: OutboxId::from_row(oldest_id),
                        field,
                        reason,
                    };
                    Ok(RefusedRows {
                        fault: RowFault::parse(&fault)
                            .map_err(|reason| corrupt("reject_reason", reason))?,
                        rows: u64::try_from(rows).unwrap_or(0),
                        since: enqueued_at
                            .parse::<Timestamp>()
                            .map_err(|error| corrupt("enqueued_at", error.to_string()))?,
                    })
                })
                .collect()
        })
    }

    /// Sends every `Rejected` row again, due at once with no failures counted. Returns how many
    /// rows went back to `Pending`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn requeue_rejected(&self) -> Result<u64, OutboxError> {
        self.write(|transaction| {
            let ids = ids_in_state(transaction, "rejected")?;
            for id in &ids {
                set_state(transaction, *id, OutboxEvent::Requeued)?;
                transaction.execute(
                    "UPDATE outbox SET failed_attempts = 0, due_at_ms = 0 WHERE id = ?1",
                    params![id.as_row()],
                )?;
            }
            Ok(ids.len() as u64)
        })
    }
}
