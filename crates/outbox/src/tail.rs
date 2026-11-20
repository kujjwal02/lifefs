//! Reading a source's rows in order as they arrive. The desktop app follows the Meet host's
//! lines this way: the host is another process, and this file is the only place both meet.

use jiff::Timestamp;
use rusqlite::params;

use crate::{Outbox, OutboxError, OutboxId};
use lifefs_core::SourceKind;

/// Where a tail read starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailFrom {
    /// Every row of each stream that has a row enqueued at or after this time, for the first
    /// read after a start: a stream live then is read from its first line, however old.
    StreamsActiveSince(Timestamp),
    /// Rows enqueued after this row.
    After(OutboxId),
}

/// One row of a tail read, in any upload state.
#[derive(Clone, PartialEq, Eq)]
pub struct TailRow {
    pub id: OutboxId,
    pub stream_key: String,
    pub body: String,
}

// The body is content (caption and chat text), which must never reach a log line.
impl std::fmt::Debug for TailRow {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TailRow")
            .field("id", &self.id)
            .field("stream_key", &self.stream_key)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

impl Outbox {
    /// Up to `max` rows of `source` from `from` on, oldest first. Sent rows stay for `KEPT_SENT`,
    /// so a reader sees every line of a live stream whatever the drainer did with it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn tail(
        &self,
        source: SourceKind,
        from: TailFrom,
        max: usize,
    ) -> Result<Vec<TailRow>, OutboxError> {
        let source: &'static str = source.into();
        let limit = i64::try_from(max).unwrap_or(i64::MAX);
        self.read(|transaction| {
            let read = |row: &rusqlite::Row<'_>| {
                Ok(TailRow {
                    id: OutboxId::from_row(row.get(0)?),
                    stream_key: row.get(1)?,
                    body: row.get(2)?,
                })
            };
            let rows = match from {
                // The stored text varies in fraction digits, so this bound is good to a second.
                TailFrom::StreamsActiveSince(since) => transaction
                    .prepare(
                        "SELECT id, stream_key, body FROM outbox
                         WHERE source = ?1 AND stream_key IN (
                             SELECT stream_key FROM outbox
                             WHERE source = ?1 AND enqueued_at >= ?2)
                         ORDER BY id LIMIT ?3",
                    )?
                    .query_map(params![source, since.to_string(), limit], read)?
                    .collect::<Result<Vec<_>, _>>()?,
                TailFrom::After(id) => transaction
                    .prepare(
                        "SELECT id, stream_key, body FROM outbox
                         WHERE source = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
                    )?
                    .query_map(params![source, id.as_row(), limit], read)?
                    .collect::<Result<Vec<_>, _>>()?,
            };
            Ok(rows)
        })
    }
}
