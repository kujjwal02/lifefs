//! The `capture_cuts` table: the user Stop each call folder still owes a cut for. A row stays
//! until the cut ran after the helper closed, so a cut an app that died owed runs at the next
//! launch.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{OptionalExtension as _, params};

use super::SegmentStore;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS capture_cuts (
    folder TEXT NOT NULL PRIMARY KEY,
    cut_at TEXT NOT NULL
) STRICT;
";

impl SegmentStore {
    /// Records that `folder` is cut at `at`, unless it already owes an earlier cut: the first
    /// Stop wins. Returns the cut the folder owes now.
    pub(crate) fn hold_cut(
        &self,
        folder: &Path,
        at: Timestamp,
    ) -> Result<Timestamp, rusqlite::Error> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let held = held_cut_in(&transaction, folder)?;
        let owed = held.map_or(at, |held_at| held_at.min(at));
        transaction.execute(
            "INSERT INTO capture_cuts (folder, cut_at) VALUES (?1, ?2)
             ON CONFLICT (folder) DO UPDATE SET cut_at = excluded.cut_at",
            params![folder.to_string_lossy(), owed.to_string()],
        )?;
        transaction.commit()?;
        Ok(owed)
    }

    /// The cut `folder` owes, if any.
    pub(crate) fn held_cut(&self, folder: &Path) -> Result<Option<Timestamp>, rusqlite::Error> {
        held_cut_in(&self.lock(), folder)
    }

    /// Forgets the cut at `at` once it ran. An earlier cut held meanwhile stays owed.
    pub(crate) fn release_cut(&self, folder: &Path, at: Timestamp) -> Result<(), rusqlite::Error> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        if held_cut_in(&transaction, folder)? == Some(at) {
            transaction.execute(
                "DELETE FROM capture_cuts WHERE folder = ?1",
                params![folder.to_string_lossy()],
            )?;
        }
        transaction.commit()
    }

    /// Every cut still owed, for the recovery at open.
    pub(crate) fn held_cuts(&self) -> Result<Vec<(PathBuf, Timestamp)>, rusqlite::Error> {
        let connection = self.lock();
        let mut statement = connection.prepare("SELECT folder, cut_at FROM capture_cuts")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (folder, cut_at) = row?;
            Ok((PathBuf::from(folder), parse_cut_at(&cut_at)?))
        })
        .collect()
    }
}

fn held_cut_in(
    connection: &rusqlite::Connection,
    folder: &Path,
) -> Result<Option<Timestamp>, rusqlite::Error> {
    let cut_at: Option<String> = connection
        .query_row(
            "SELECT cut_at FROM capture_cuts WHERE folder = ?1",
            params![folder.to_string_lossy()],
            |row| row.get(0),
        )
        .optional()?;
    cut_at.as_deref().map(parse_cut_at).transpose()
}

fn parse_cut_at(text: &str) -> Result<Timestamp, rusqlite::Error> {
    text.parse().map_err(|error: jiff::Error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}
