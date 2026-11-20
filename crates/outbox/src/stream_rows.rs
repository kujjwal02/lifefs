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
    /// each row whose event kind (`$.event.kind`) is in `marks`, and the newest row whose kind is
    /// in `timed`. That is all a rejoin judgement reads, so the read does not hand back every
    /// line of a long session. The caller owns the event schema and names both kind lists, so a
    /// kind its parser cannot time never hides the newest line it can. The host writes every body
    /// as JSON, so the JSON functions never meet a malformed one.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn meet_session_marks_until(
        &self,
        session_id: &str,
        until: Timestamp,
        kinds: MarkKinds<'_>,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let marks = kind_list(kinds.marks);
        let timed = kind_list(kinds.timed);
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
                   AND (json_extract(body, '$.event.kind') IN (SELECT value FROM json_each(?4))
                        OR id = (SELECT id FROM session
                                 WHERE observed_ms <= ?3
                                   AND json_extract(body, '$.event.kind')
                                       IN (SELECT value FROM json_each(?5))
                                 ORDER BY observed_ms DESC, id DESC LIMIT 1))
                 ORDER BY id",
            )?;
            let rows = statement.query_map(
                params![source, session_id, until_ms, marks, timed],
                stored_row,
            )?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

/// The event kinds a stream read picks, as the producer's parser names them.
#[derive(Debug, Clone, Copy)]
pub struct MarkKinds<'a> {
    /// Every row of these kinds is read.
    pub marks: &'a [&'a str],
    /// The newest row of these kinds is read.
    pub timed: &'a [&'a str],
}

/// A JSON array of the kinds, for `json_each`: SQLite binds no list.
fn kind_list(kinds: &[&str]) -> String {
    serde_json::Value::from(kinds.to_vec()).to_string()
}

fn stored_row(row: &Row<'_>) -> rusqlite::Result<StoredRow> {
    Ok(StoredRow {
        external_id: row.get(0)?,
        body: row.get(1)?,
    })
}
