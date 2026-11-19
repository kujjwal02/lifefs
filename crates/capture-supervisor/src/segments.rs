//! The `capture_segments` table: one row per stem of each segment the helper was told to record.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallKey, Stem};
use rusqlite::{Connection, params};

const LOCK_WAIT: Duration = Duration::from_secs(5);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS capture_segments (
    call_key   TEXT NOT NULL,
    folder     TEXT NOT NULL,
    stem       TEXT NOT NULL CHECK (stem IN ('local', 'remote')),
    segment    INTEGER NOT NULL,
    state      TEXT NOT NULL CHECK (state IN ('requested', 'open', 'closed', 'interrupted')),
    started_at TEXT NOT NULL,
    PRIMARY KEY (folder, stem, segment)
) STRICT;
CREATE INDEX IF NOT EXISTS capture_segments_call_key ON capture_segments (call_key);
";

/// Where one stem of one segment stands.
///
/// | From | Event | To |
/// |---|---|---|
/// | none | the helper is told to start the segment | `Requested` |
/// | `Requested` | the stem delivers its first buffer | `Open` |
/// | `Requested`, `Open` | the helper exits cleanly or reports the segment closed | `Closed` |
/// | `Requested`, `Open` | the helper fails or is killed | `Interrupted` |
///
/// `Closed` and `Interrupted` are final. The SQL of each write names the states it leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentEnd {
    Closed,
    Interrupted,
}

impl SegmentEnd {
    const fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Interrupted => "interrupted",
        }
    }
}

const fn stem_name(stem: Stem) -> &'static str {
    match stem {
        Stem::Local => "local",
        Stem::Remote => "remote",
    }
}

/// The SQLite file of segment rows. Safe to share between threads.
pub(crate) struct SegmentStore {
    connection: Mutex<Connection>,
}

impl SegmentStore {
    pub(crate) fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(LOCK_WAIT)?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// One above the highest segment the folder has a row for, from 1.
    pub(crate) fn next_segment(&self, folder: &Path) -> Result<u32, rusqlite::Error> {
        self.lock().query_row(
            "SELECT COALESCE(MAX(segment), 0) + 1 FROM capture_segments WHERE folder = ?1",
            params![folder.to_string_lossy()],
            |row| row.get(0),
        )
    }

    /// Reserves the segment number for both stems before the helper hears it.
    pub(crate) fn request(
        &self,
        call_key: &CallKey,
        folder: &Path,
        segment: u32,
        at: Timestamp,
    ) -> Result<(), rusqlite::Error> {
        let connection = self.lock();
        for stem in [Stem::Local, Stem::Remote] {
            connection.execute(
                "INSERT INTO capture_segments (call_key, folder, stem, segment, state, started_at)
                 VALUES (?1, ?2, ?3, ?4, 'requested', ?5)
                 ON CONFLICT (folder, stem, segment) DO NOTHING",
                params![
                    call_key.as_str(),
                    folder.to_string_lossy(),
                    stem_name(stem),
                    segment,
                    at.to_string()
                ],
            )?;
        }
        Ok(())
    }

    /// The stem delivered its first buffer at `at`.
    pub(crate) fn open_stem(
        &self,
        folder: &Path,
        stem: Stem,
        segment: u32,
        at: Timestamp,
    ) -> Result<(), rusqlite::Error> {
        self.lock().execute(
            "UPDATE capture_segments SET state = 'open', started_at = ?4
             WHERE folder = ?1 AND stem = ?2 AND segment = ?3 AND state = 'requested'",
            params![
                folder.to_string_lossy(),
                stem_name(stem),
                segment,
                at.to_string()
            ],
        )?;
        Ok(())
    }

    /// Ends both stems of one segment.
    pub(crate) fn end_segment(
        &self,
        folder: &Path,
        segment: u32,
        end: SegmentEnd,
    ) -> Result<(), rusqlite::Error> {
        self.lock().execute(
            "UPDATE capture_segments SET state = ?3
             WHERE folder = ?1 AND segment = ?2 AND state IN ('requested', 'open')",
            params![folder.to_string_lossy(), segment, end.name()],
        )?;
        Ok(())
    }

    /// Ends every segment of the folder that is not final yet.
    pub(crate) fn end_all(&self, folder: &Path, end: SegmentEnd) -> Result<(), rusqlite::Error> {
        self.lock().execute(
            "UPDATE capture_segments SET state = ?2
             WHERE folder = ?1 AND state IN ('requested', 'open')",
            params![folder.to_string_lossy(), end.name()],
        )?;
        Ok(())
    }
}
