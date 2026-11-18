//! Reads mc's `meetings` table from the backup copy, opened `mode=ro`.

use std::path::Path;

use lifefs_core::legacy::{LEGACY_MEETING_COLUMNS, LegacyMeetingRow};
use rusqlite::{Connection, OpenFlags, Row};

use crate::error::ImportError;

/// One mc row: the columns core maps to jobs, plus what the other records need. Text columns
/// hold content (titles, extractions) and error text: they go to records, never to messages.
pub(crate) struct McRow {
    pub legacy: LegacyMeetingRow,
    pub input_path: String,
    pub started_at: String,
    pub title: Option<String>,
    pub calendar_match_json: Option<String>,
    pub extraction_json: Option<String>,
    pub extraction_provider: Option<String>,
    pub note_path: Option<String>,
    pub note_sha256: Option<String>,
    pub pending_note_sha256s: Option<String>,
    pub note_section_sha256s: Option<String>,
    pub created_at: String,
}

impl McRow {
    /// The row's state as `scripts/mc-counts.ts` labels it, after mc's `Meeting::state`: a
    /// failure wins, then a scheduled extraction, then the finished step.
    pub(crate) fn state_label(&self) -> String {
        let row = &self.legacy;
        if row.failure.is_some() {
            return format!(
                "failed-{}",
                row.failure_kind.as_deref().unwrap_or("uninferred")
            );
        }
        if row.next_extraction_at_ms.is_some() {
            return "extraction-pending".to_owned();
        }
        match (row.finished_step.as_str(), row.has_extraction_json) {
            ("written", false) => "written-without-notes".to_owned(),
            ("written", true) => "written-with-notes".to_owned(),
            (step, _) => step.to_owned(),
        }
    }
}

pub(crate) async fn read_rows(jobs_db: &Path) -> Result<Vec<McRow>, ImportError> {
    let path = jobs_db.to_owned();
    tokio::task::spawn_blocking(move || read_rows_blocking(&path)).await?
}

fn read_rows_blocking(path: &Path) -> Result<Vec<McRow>, ImportError> {
    let db_error = |source| ImportError::JobsDb {
        path: path.to_owned(),
        source,
    };
    let mut uri = url::Url::from_file_path(path).map_err(|()| ImportError::NotAbsolute {
        path: path.to_owned(),
    })?;
    uri.set_query(Some("mode=ro"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(uri.as_str(), flags).map_err(db_error)?;
    let sql = format!(
        "SELECT {LEGACY_MEETING_COLUMNS}, input_path, started_at, title, calendar_match_json, \
         extraction_json, extraction_provider, note_path, note_sha256, pending_note_sha256s, \
         note_section_sha256s, created_at FROM meetings ORDER BY id"
    );
    let mut statement = connection.prepare(&sql).map_err(db_error)?;
    let rows = statement.query_map([], row_from).map_err(db_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
}

fn row_from(row: &Row<'_>) -> rusqlite::Result<McRow> {
    Ok(McRow {
        legacy: LegacyMeetingRow {
            id: row.get(0)?,
            input_kind: row.get(1)?,
            input_revision: row.get(2)?,
            finished_step: row.get(3)?,
            failure: row.get(4)?,
            failure_kind: row.get(5)?,
            extraction_error: row.get(6)?,
            extraction_attempts: row.get(7)?,
            next_extraction_at_ms: row.get(8)?,
            has_extraction_json: row.get(9)?,
            updated_at: row.get(10)?,
        },
        input_path: row.get(11)?,
        started_at: row.get(12)?,
        title: row.get(13)?,
        calendar_match_json: row.get(14)?,
        extraction_json: row.get(15)?,
        extraction_provider: row.get(16)?,
        note_path: row.get(17)?,
        note_sha256: row.get(18)?,
        pending_note_sha256s: row.get(19)?,
        note_section_sha256s: row.get(20)?,
        created_at: row.get(21)?,
    })
}
