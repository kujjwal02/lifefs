//! Reading back the rows of one stream. A producer that restarts reads here what it already
//! handed over, and the Meet host reads how a call it may continue stood at a new start.

use jiff::{Timestamp, Unit};
use lifefs_core::SourceKind;
use rusqlite::{Row, params};

use crate::{Outbox, OutboxError};

/// A row of one stream as the outbox holds it, in any state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRow {
    pub external_id: String,
    pub body: String,
}

impl Outbox {
    /// Every row of one stream, oldest first, in any state. Sent rows stay for `KEPT_SENT`, so a
    /// producer that restarts reads here what it already handed over.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn stream_rows(
        &self,
        source: SourceKind,
        stream_key: &str,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let source: &'static str = source.into();
        self.read(|transaction| {
            let mut statement = transaction.prepare_cached(
                "SELECT external_id, body FROM outbox WHERE source = ?1 AND stream_key = ?2
                 ORDER BY id",
            )?;
            let rows = statement.query_map(params![source, stream_key], stored_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

impl Outbox {
    /// The rows of the Meet session `session_id` captured at or before `until`, oldest first:
    /// each end, stop and resume, and the newest row of any kind. That is all a rejoin judgement
    /// reads, so the read does not hand back every line of a long session. The newest row is the
    /// newest with an event time (`$.event.at`): a row the reader cannot time, such as an event
    /// kind a newer extension wrote, must not hide the newest line it can. The host writes every
    /// body as JSON, so the JSON functions never meet a malformed one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn meet_session_marks_until(
        &self,
        session_id: &str,
        until: Timestamp,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let source: &'static str = SourceKind::Meet.into();
        // Rounding fails only at the ends of the time range, where the unrounded time serves.
        let until_ms = until
            .round(Unit::Millisecond)
            .unwrap_or(until)
            .as_millisecond();
        self.read(|transaction| {
            // `observed_at` is RFC 3339 text with any number of fraction digits, which only
            // compares as a time once SQLite reads it as one. SQLite rounds it to the nearest
            // millisecond, and `until_ms` is rounded the same way.
            let mut statement = transaction.prepare_cached(
                "WITH session AS (
                     SELECT id, external_id, body,
                            CAST(ROUND(unixepoch(observed_at, 'subsec') * 1000) AS INTEGER)
                                AS observed_ms
                     FROM outbox WHERE source = ?1 AND stream_key = ?2)
                 SELECT external_id, body FROM session
                 WHERE observed_ms <= ?3
                   AND (json_extract(body, '$.event.kind')
                            IN ('call_ended', 'recording_stopped', 'recording_resumed')
                        OR id = (SELECT id FROM session
                                 WHERE observed_ms <= ?3
                                   AND json_extract(body, '$.event.at') IS NOT NULL
                                 ORDER BY observed_ms DESC, id DESC LIMIT 1))
                 ORDER BY id",
            )?;
            let rows = statement.query_map(params![source, session_id, until_ms], stored_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

fn stored_row(row: &Row<'_>) -> rusqlite::Result<StoredRow> {
    Ok(StoredRow {
        external_id: row.get(0)?,
        body: row.get(1)?,
    })
}
