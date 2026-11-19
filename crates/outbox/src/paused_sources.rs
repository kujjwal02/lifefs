//! The sources the user paused in the desktop app. The desktop writes the list; the native host
//! reads it, refuses new Meet events while `meet` is in it, and tells each tab to pause. Both are
//! different processes on the same file, as with stop requests.

use jiff::Timestamp;
use lifefs_core::{SourceKind, VariantArray as _};
use rusqlite::params;

use crate::{Outbox, OutboxError};

impl Outbox {
    /// Replaces the paused list. A source that stays paused keeps its `paused_at`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn set_paused_sources(&self, paused: &[SourceKind]) -> Result<(), OutboxError> {
        let names: Vec<&'static str> = paused.iter().map(|source| (*source).into()).collect();
        let listed = serde_json::Value::from(names.clone()).to_string();
        self.write(|transaction| {
            transaction.execute(
                "DELETE FROM paused_sources WHERE source NOT IN (SELECT value FROM json_each(?1))",
                params![listed],
            )?;
            for name in &names {
                transaction.execute(
                    "INSERT INTO paused_sources (source, paused_at) VALUES (?1, ?2)
                     ON CONFLICT (source) DO NOTHING",
                    params![name, Timestamp::now().to_string()],
                )?;
            }
            Ok(())
        })
    }

    /// Whether the user paused `source`.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn is_source_paused(&self, source: SourceKind) -> Result<bool, OutboxError> {
        let name: &'static str = source.into();
        self.write(|transaction| {
            let count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM paused_sources WHERE source = ?1",
                params![name],
                |row| row.get(0),
            )?;
            Ok(count > 0)
        })
    }

    /// Every source the user paused, as the desktop last wrote it.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn paused_sources(&self) -> Result<Vec<SourceKind>, OutboxError> {
        let mut paused = Vec::new();
        for source in SourceKind::VARIANTS {
            if self.is_source_paused(*source)? {
                paused.push(*source);
            }
        }
        Ok(paused)
    }
}
