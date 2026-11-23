//! The `capture_segments` table: one row per stem of each segment the helper was told to record.

mod capture_lines;
mod cuts;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{CallKey, Stem};
use rusqlite::{Connection, params};

pub(crate) use capture_lines::{EndLine, UnendedCapture};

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
/// | `Requested` | `FirstBuffer` | `Open` |
/// | `Requested`, `Open` | `Ended(Closed)` | `Closed` |
/// | `Requested`, `Open` | `Ended(Interrupted)` | `Interrupted` |
///
/// `Closed` and `Interrupted` are final: `segment_step` refuses every event there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentState {
    Requested,
    Open,
    Closed,
    Interrupted,
}

/// How a segment's helper let it go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentEnd {
    /// The helper exited cleanly or reported the segment closed.
    Closed,
    /// The helper failed, was killed, or the app died while it ran.
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentEvent {
    /// The stem delivered its first buffer at `at`, which becomes the row's `started_at`.
    FirstBuffer {
        at: Timestamp,
    },
    Ended(SegmentEnd),
}

impl SegmentEvent {
    const fn name(self) -> &'static str {
        match self {
            Self::FirstBuffer { .. } => "first_buffer",
            Self::Ended(SegmentEnd::Closed) => "ended_closed",
            Self::Ended(SegmentEnd::Interrupted) => "ended_interrupted",
        }
    }
}

/// The state after `event`, or `None` when the table has no rule for it.
pub(crate) const fn segment_step(
    current: SegmentState,
    event: SegmentEvent,
) -> Option<SegmentState> {
    match (current, event) {
        (SegmentState::Requested, SegmentEvent::FirstBuffer { .. }) => Some(SegmentState::Open),
        (SegmentState::Requested | SegmentState::Open, SegmentEvent::Ended(SegmentEnd::Closed)) => {
            Some(SegmentState::Closed)
        }
        (
            SegmentState::Requested | SegmentState::Open,
            SegmentEvent::Ended(SegmentEnd::Interrupted),
        ) => Some(SegmentState::Interrupted),
        (SegmentState::Open, SegmentEvent::FirstBuffer { .. })
        | (
            SegmentState::Closed | SegmentState::Interrupted,
            SegmentEvent::FirstBuffer { .. } | SegmentEvent::Ended(_),
        ) => None,
    }
}

impl SegmentState {
    const fn name(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Interrupted => "interrupted",
        }
    }

    fn parse(name: &str) -> Result<Self, rusqlite::Error> {
        match name {
            "requested" => Ok(Self::Requested),
            "open" => Ok(Self::Open),
            "closed" => Ok(Self::Closed),
            "interrupted" => Ok(Self::Interrupted),
            other => Err(rusqlite::Error::InvalidColumnType(
                0,
                format!("state {other:?}: use requested, open, closed or interrupted"),
                rusqlite::types::Type::Text,
            )),
        }
    }
}

const fn stem_name(stem: Stem) -> &'static str {
    match stem {
        Stem::Local => "local",
        Stem::Remote => "remote",
    }
}

/// Which rows a write reads before it steps them.
enum RowFilter<'a> {
    Folder(&'a Path),
    Segment(&'a Path, u32),
    Stem(&'a Path, Stem, u32),
    /// Every row of every folder, for the recovery at open.
    All,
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
        connection.execute_batch(capture_lines::SCHEMA)?;
        connection.execute_batch(cuts::SCHEMA)?;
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
        self.transition(
            &RowFilter::Stem(folder, stem, segment),
            SegmentEvent::FirstBuffer { at },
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
        self.transition(
            &RowFilter::Segment(folder, segment),
            SegmentEvent::Ended(end),
        )?;
        Ok(())
    }

    /// Ends every segment of the folder that is not final yet.
    pub(crate) fn end_all(&self, folder: &Path, end: SegmentEnd) -> Result<(), rusqlite::Error> {
        self.transition(&RowFilter::Folder(folder), SegmentEvent::Ended(end))?;
        Ok(())
    }

    /// Ends every row an app that died left open, since no helper of this app runs yet. Returns
    /// the folders those rows were in.
    pub(crate) fn interrupt_unfinished(&self) -> Result<Vec<PathBuf>, rusqlite::Error> {
        let mut folders = self.transition(
            &RowFilter::All,
            SegmentEvent::Ended(SegmentEnd::Interrupted),
        )?;
        folders.sort();
        folders.dedup();
        Ok(folders)
    }

    /// Steps each row `filter` names through `segment_step` and writes the rows that move, in one
    /// transaction. Returns the folder of each row that moved.
    fn transition(
        &self,
        filter: &RowFilter<'_>,
        event: SegmentEvent,
    ) -> Result<Vec<PathBuf>, rusqlite::Error> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let rows = read_rows(&transaction, filter)?;
        let mut moved = Vec::new();
        for (folder, stem, segment, state) in rows {
            let current = SegmentState::parse(&state)?;
            let Some(next) = segment_step(current, event) else {
                log_segment_refused(current, event);
                continue;
            };
            match event {
                SegmentEvent::FirstBuffer { at } => transaction.execute(
                    "UPDATE capture_segments SET state = ?4, started_at = ?5
                     WHERE folder = ?1 AND stem = ?2 AND segment = ?3",
                    params![folder, stem, segment, next.name(), at.to_string()],
                )?,
                SegmentEvent::Ended(_) => transaction.execute(
                    "UPDATE capture_segments SET state = ?4
                     WHERE folder = ?1 AND stem = ?2 AND segment = ?3",
                    params![folder, stem, segment, next.name()],
                )?,
            };
            moved.push(PathBuf::from(folder));
        }
        transaction.commit()?;
        Ok(moved)
    }
}

/// DEBUG, not WARN: ending a whole folder steps its final rows too, and they refuse by design.
fn log_segment_refused(from: SegmentState, event: SegmentEvent) {
    tracing::debug!(
        lifecycle.name = "capture_segment",
        lifecycle.from = from.name(),
        lifecycle.event = event.name(),
        "capture segment row refused an event"
    );
}

type SegmentRow = (String, String, u32, String);

fn read_rows(
    connection: &Connection,
    filter: &RowFilter<'_>,
) -> Result<Vec<SegmentRow>, rusqlite::Error> {
    const COLUMNS: &str = "SELECT folder, stem, segment, state FROM capture_segments";
    let read = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?));
    match filter {
        RowFilter::Folder(folder) => connection
            .prepare(&format!("{COLUMNS} WHERE folder = ?1"))?
            .query_map(params![folder.to_string_lossy()], read)?
            .collect(),
        RowFilter::Segment(folder, segment) => connection
            .prepare(&format!("{COLUMNS} WHERE folder = ?1 AND segment = ?2"))?
            .query_map(params![folder.to_string_lossy(), segment], read)?
            .collect(),
        RowFilter::Stem(folder, stem, segment) => connection
            .prepare(&format!(
                "{COLUMNS} WHERE folder = ?1 AND stem = ?2 AND segment = ?3"
            ))?
            .query_map(
                params![folder.to_string_lossy(), stem_name(*stem), segment],
                read,
            )?
            .collect(),
        // Final rows stay final, so only the two states `segment_step` moves are read.
        RowFilter::All => connection
            .prepare(&format!("{COLUMNS} WHERE state IN ('requested', 'open')"))?
            .query_map([], read)?
            .collect(),
    }
}
