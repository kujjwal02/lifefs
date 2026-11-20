//! The `capture_end_lines` table: whether each folder whose `capture_started` reached the outbox
//! has its `capture_ended` there too. A stop whose line the outbox refused, and a capture the
//! app died in, both keep a row that the next `Supervisor::new` writes the line for.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use lifefs_core::CallKey;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::SegmentStore;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS capture_end_lines (
    folder   TEXT PRIMARY KEY,
    call_key TEXT NOT NULL,
    state    TEXT NOT NULL CHECK (state IN ('running', 'owed', 'written')),
    ended_at TEXT,
    CHECK ((state = 'running') = (ended_at IS NULL))
) STRICT;
";

/// Where the `capture_ended` line of one folder stands.
///
/// | From | Event | To |
/// |---|---|---|
/// | none | `capture_started` is stored | `Running` |
/// | `Running` | `Ended { at }` | `Owed { at }` |
/// | `Owed` | `Stored` | `Written` |
///
/// `Written` is final. `at` stays as first set, so a line written again has the same id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EndLine {
    Running,
    Owed { at: Timestamp },
    Written,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndLineEvent {
    Ended { at: Timestamp },
    Stored,
}

const fn end_line_step(current: EndLine, event: EndLineEvent) -> Option<EndLine> {
    match (current, event) {
        (EndLine::Running, EndLineEvent::Ended { at }) => Some(EndLine::Owed { at }),
        (EndLine::Owed { .. }, EndLineEvent::Stored) => Some(EndLine::Written),
        (EndLine::Running | EndLine::Written, EndLineEvent::Stored)
        | (EndLine::Owed { .. } | EndLine::Written, EndLineEvent::Ended { .. }) => None,
    }
}

/// A folder whose `capture_ended` is not in the outbox.
#[derive(Debug, Clone)]
pub(crate) struct UnendedCapture {
    pub(crate) call_key: CallKey,
    pub(crate) folder: PathBuf,
    pub(crate) end: EndLine,
}

impl SegmentStore {
    /// `capture_started` of `folder` is in the outbox, so a `capture_ended` is owed at its end.
    pub(crate) fn note_started_line(
        &self,
        call_key: &CallKey,
        folder: &Path,
    ) -> Result<(), rusqlite::Error> {
        self.lock().execute(
            "INSERT INTO capture_end_lines (folder, call_key, state) VALUES (?1, ?2, 'running')
             ON CONFLICT (folder) DO NOTHING",
            params![folder.to_string_lossy(), call_key.as_str()],
        )?;
        Ok(())
    }

    /// The capture of `folder` ended at `at`. Returns the end time the line must carry: `at`, or
    /// the one an earlier end set.
    pub(crate) fn note_capture_ended(
        &self,
        folder: &Path,
        at: Timestamp,
    ) -> Result<Option<Timestamp>, rusqlite::Error> {
        let connection = self.lock();
        let Some(current) = read_end_line(&connection, folder)? else {
            return Ok(None);
        };
        let next = end_line_step(current, EndLineEvent::Ended { at });
        if let Some(EndLine::Owed { at }) = next {
            write_end_line(&connection, folder, EndLine::Owed { at })?;
        }
        Ok(match next.unwrap_or(current) {
            EndLine::Owed { at } => Some(at),
            EndLine::Running | EndLine::Written => None,
        })
    }

    /// The outbox took `capture_ended` of `folder`.
    pub(crate) fn note_end_line_stored(&self, folder: &Path) -> Result<(), rusqlite::Error> {
        let connection = self.lock();
        let Some(current) = read_end_line(&connection, folder)? else {
            return Ok(());
        };
        if let Some(next) = end_line_step(current, EndLineEvent::Stored) {
            write_end_line(&connection, folder, next)?;
        }
        Ok(())
    }

    /// Every folder whose `capture_ended` is not in the outbox.
    pub(crate) fn unended_captures(&self) -> Result<Vec<UnendedCapture>, rusqlite::Error> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT folder, call_key, state, ended_at FROM capture_end_lines
             WHERE state IN ('running', 'owed')",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut unended = Vec::new();
        for row in rows {
            let (folder, call_key, state, ended_at) = row?;
            let call_key = CallKey::parse(&call_key).map_err(|error| text_error(&error))?;
            unended.push(UnendedCapture {
                call_key,
                folder: PathBuf::from(folder),
                end: parse_end_line(&state, ended_at.as_deref())?,
            });
        }
        Ok(unended)
    }
}

fn read_end_line(
    connection: &Connection,
    folder: &Path,
) -> Result<Option<EndLine>, rusqlite::Error> {
    let row = connection
        .query_row(
            "SELECT state, ended_at FROM capture_end_lines WHERE folder = ?1",
            params![folder.to_string_lossy()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    row.map(|(state, ended_at)| parse_end_line(&state, ended_at.as_deref()))
        .transpose()
}

fn write_end_line(
    connection: &Connection,
    folder: &Path,
    end: EndLine,
) -> Result<(), rusqlite::Error> {
    let (state, ended_at) = match end {
        EndLine::Running => ("running", None),
        EndLine::Owed { at } => ("owed", Some(at.to_string())),
        // The time is no longer needed once the line is stored.
        EndLine::Written => ("written", None),
    };
    connection.execute(
        "UPDATE capture_end_lines SET state = ?2, ended_at = COALESCE(?3, ended_at)
         WHERE folder = ?1",
        params![folder.to_string_lossy(), state, ended_at],
    )?;
    Ok(())
}

fn parse_end_line(state: &str, ended_at: Option<&str>) -> Result<EndLine, rusqlite::Error> {
    match (state, ended_at) {
        ("running", None) => Ok(EndLine::Running),
        ("owed", Some(at)) => at
            .parse()
            .map(|at| EndLine::Owed { at })
            .map_err(|error| text_error(&error)),
        ("written", _) => Ok(EndLine::Written),
        (other, _) => Err(text_error(&format!(
            "end line state {other:?} with ended_at {ended_at:?}: use running with no time, or \
             owed with a time, or written"
        ))),
    }
}

fn text_error(error: &dyn std::fmt::Display) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(0, error.to_string(), rusqlite::types::Type::Text)
}
