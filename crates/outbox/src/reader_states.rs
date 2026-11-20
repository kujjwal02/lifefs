//! The reader state a device source resumes from after an app restart (E6), kept on this Mac. The
//! Mac owns its readers' judgements, so a declined huddle stays declined while the server is down.
//! The outbox stores the object as given and never reads inside it.

use lifefs_core::SourceKind;
use rusqlite::{OptionalExtension as _, params};

use crate::{Outbox, OutboxError};

impl Outbox {
    /// The reader state `source` stored last, or `None` when it never stored one.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptReaderState` for a stored value that does not parse.
    pub fn reader_state(
        &self,
        source: SourceKind,
    ) -> Result<Option<serde_json::Value>, OutboxError> {
        let name: &'static str = source.into();
        let stored = self.read(|transaction| {
            Ok(transaction
                .query_row(
                    "SELECT reader_state FROM reader_states WHERE source = ?1",
                    params![name],
                    |row| row.get::<_, String>(0),
                )
                .optional()?)
        })?;
        stored
            .map(|text| {
                serde_json::from_str(&text)
                    .map_err(|_| OutboxError::CorruptReaderState { source_kind: name })
            })
            .transpose()
    }

    /// Replaces the reader state of `source`. Commits before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn put_reader_state(
        &self,
        source: SourceKind,
        reader_state: &serde_json::Value,
    ) -> Result<(), OutboxError> {
        let name: &'static str = source.into();
        let text = reader_state.to_string();
        self.write(|transaction| {
            transaction.execute(
                "INSERT INTO reader_states (source, reader_state) VALUES (?1, ?2)
                 ON CONFLICT (source) DO UPDATE SET reader_state = ?2",
                params![name, text],
            )?;
            Ok(())
        })
    }
}
