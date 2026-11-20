//! Reading back the rows of one stream. A producer that restarts reads here what it already
//! handed over, and the Meet host reads how a call it may continue ended.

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

    /// The newest `max` rows of one stream, newest first, in any state.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn newest_stream_rows(
        &self,
        source: SourceKind,
        stream_key: &str,
        max: usize,
    ) -> Result<Vec<StoredRow>, OutboxError> {
        let source: &'static str = source.into();
        let max = i64::try_from(max).unwrap_or(i64::MAX);
        self.read(|transaction| {
            let mut statement = transaction.prepare_cached(
                "SELECT external_id, body FROM outbox WHERE source = ?1 AND stream_key = ?2
                 ORDER BY id DESC LIMIT ?3",
            )?;
            let rows = statement.query_map(params![source, stream_key, max], stored_row)?;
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
