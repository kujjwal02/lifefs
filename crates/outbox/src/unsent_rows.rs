//! Whether rows of a source still wait for the server, for the Mac's transcribe step, which
//! waits on unsent caption rows (decision 151).

use jiff::Timestamp;
use lifefs_core::SourceKind;
use rusqlite::params;

use crate::{Outbox, OutboxError, OutboxId};

impl Outbox {
    /// Whether a row of `source` observed at or before `until` waits for the server: pending, or
    /// claimed by a drainer. The times are compared as timestamps, since their text forms do
    /// not sort.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptRow` for a time that does not parse.
    pub fn holds_unsent_until(
        &self,
        source: SourceKind,
        until: Timestamp,
    ) -> Result<bool, OutboxError> {
        let source: &'static str = source.into();
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT id, observed_at FROM outbox WHERE source = ?1 AND state IN ('pending', 'sending')",
        )?;
        let mut rows = statement.query(params![source])?;
        while let Some(row) = rows.next()? {
            let id = OutboxId::from_row(row.get(0)?);
            let observed_at_text: String = row.get(1)?;
            let observed_at =
                observed_at_text
                    .parse::<Timestamp>()
                    .map_err(|error| OutboxError::CorruptRow {
                        id,
                        field: "observed_at",
                        reason: error.to_string(),
                    })?;
            if observed_at <= until {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
