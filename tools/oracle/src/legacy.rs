//! The legacy engine: meeting-capture 0.14.0's own parsers and job store reader, run in-process.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, Row};
use serde::Serialize;
use serde_json::Value;

use crate::clone::{InputKind, relative_to_data_folder};

/// Why a legacy parser refused an input. Carries line numbers and field paths, never input text:
/// mc's own error messages quote serde errors, which can hold caption text.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "failure", rename_all = "kebab-case")]
pub enum ParseFailure {
    Unreadable,
    InvalidLine { line: usize },
    NoEvents,
    NoStartedLine,
    UnsupportedSchema { found: u32 },
    NotSerializable,
}

impl ParseFailure {
    pub fn label(&self) -> String {
        match self {
            ParseFailure::Unreadable => "unreadable".to_owned(),
            ParseFailure::InvalidLine { line } => format!("invalid line {line}"),
            ParseFailure::NoEvents => "no events".to_owned(),
            ParseFailure::NoStartedLine => "no started line".to_owned(),
            ParseFailure::UnsupportedSchema { found } => format!("unsupported schema {found}"),
            ParseFailure::NotSerializable => "transcript not serializable".to_owned(),
        }
    }
}

/// mc's transcript for one stored input, as JSON, exactly as `pipeline::intake::parse` builds it.
pub fn parse(kind: InputKind, input: &[u8]) -> Result<Value, ParseFailure> {
    let transcript = match kind {
        InputKind::BrowserCallLog => {
            sources::browser_call::parse(input).map_err(|error| match error {
                sources::browser_call::ParseError::InvalidLine { line, .. } => {
                    ParseFailure::InvalidLine { line }
                }
                sources::browser_call::ParseError::NoEvents => ParseFailure::NoEvents,
            })
        }
        InputKind::SlackHuddleLog => {
            sources::slack_huddle::parse(input).map_err(|error| match error {
                sources::slack_huddle::ParseError::InvalidLine { line, .. } => {
                    ParseFailure::InvalidLine { line }
                }
                sources::slack_huddle::ParseError::NoStartedLine => ParseFailure::NoStartedLine,
                sources::slack_huddle::ParseError::Schema { found } => {
                    ParseFailure::UnsupportedSchema { found }
                }
            })
        }
    }?;
    serde_json::to_value(&transcript).map_err(|_| ParseFailure::NotSerializable)
}

/// One `meetings` row as mc's job store reads it. The state columns keep their stored values,
/// which is the input `lifefs-core::legacy::job_from_legacy` maps.
#[derive(Debug, Clone, Serialize)]
pub struct LegacyJobRow {
    pub meeting_id: i64,
    pub input_kind: InputKind,
    /// Below mc's data folder, such as `huddles/<file>.jsonl`.
    pub input_relative_path: Option<PathBuf>,
    pub input_revision: i64,
    pub finished_step: String,
    pub failure_kind: Option<String>,
    pub extraction_attempts: i64,
    pub next_extraction_at: Option<Timestamp>,
    pub updated_at: Timestamp,
    /// `jobs::JobState::label` of the row, the state mc's tray showed.
    pub mc_state: &'static str,
}

/// A row mc's own reader rejects. Names the column, never its value.
#[derive(Debug, Clone, Serialize)]
pub struct RejectedRow {
    pub meeting_id: i64,
    pub column: &'static str,
}

#[derive(Debug, thiserror::Error)]
pub enum JobStoreError {
    #[error("cannot read mc job store {path}: {source}")]
    Sqlite {
        path: PathBuf,
        source: rusqlite::Error,
    },
}

/// Every `meetings` row of an imported [`InputKind`] by id, read through mc's `read_meeting`.
/// Rows of skipped legacy input are left out. Opens SQLite read-only.
pub fn read_job_rows(
    job_store: &Path,
) -> Result<Vec<Result<LegacyJobRow, RejectedRow>>, JobStoreError> {
    let sqlite_error = |source| JobStoreError::Sqlite {
        path: job_store.to_path_buf(),
        source,
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(job_store, flags).map_err(sqlite_error)?;
    let mut statement = connection
        .prepare(&format!(
            "SELECT {} FROM meetings ORDER BY id",
            jobs::MEETING_COLUMNS
        ))
        .map_err(sqlite_error)?;
    let rows = statement.query_map([], read_row).map_err(sqlite_error)?;
    let rows = rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_error)?;
    Ok(rows.into_iter().flatten().collect())
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<Option<Result<LegacyJobRow, RejectedRow>>> {
    let stored_kind: String = row.get("input_kind")?;
    let Some(input_kind) = InputKind::from_stored(&stored_kind) else {
        return Ok(None);
    };
    read_imported_row(row, input_kind).map(Some)
}

fn read_imported_row(
    row: &Row<'_>,
    input_kind: InputKind,
) -> rusqlite::Result<Result<LegacyJobRow, RejectedRow>> {
    let meeting = match jobs::read_meeting(row)? {
        Ok(meeting) => meeting,
        Err(error) => return Ok(Err(rejected(row.get("id")?, &error))),
    };
    let next_extraction_at_ms: Option<i64> = row.get("next_extraction_at_ms")?;
    let next_extraction_at = match next_extraction_at_ms.map(Timestamp::from_millisecond) {
        None => None,
        Some(Ok(at)) => Some(at),
        Some(Err(_)) => {
            return Ok(Err(RejectedRow {
                meeting_id: meeting.id.as_i64(),
                column: "next_extraction_at_ms",
            }));
        }
    };
    Ok(Ok(LegacyJobRow {
        meeting_id: meeting.id.as_i64(),
        input_kind,
        input_relative_path: relative_to_data_folder(&meeting.input_path),
        input_revision: meeting.input_revision,
        finished_step: row.get("finished_step")?,
        failure_kind: row.get("failure_kind")?,
        extraction_attempts: row.get("extraction_attempts")?,
        next_extraction_at,
        updated_at: meeting.updated_at,
        mc_state: meeting.state().label(),
    }))
}

fn rejected(meeting_id: i64, error: &jobs::StoreError) -> RejectedRow {
    let column = match error {
        jobs::StoreError::InvalidColumn { column, .. } => column,
        jobs::StoreError::Sqlite(_)
        | jobs::StoreError::SchemaTooNew { .. }
        | jobs::StoreError::Lock { .. }
        | jobs::StoreError::NotFound(_)
        | jobs::StoreError::Superseded(_)
        | jobs::StoreError::LeaseLost(_)
        | jobs::StoreError::NotePathAlreadySet(_) => "unknown",
    };
    RejectedRow { meeting_id, column }
}
