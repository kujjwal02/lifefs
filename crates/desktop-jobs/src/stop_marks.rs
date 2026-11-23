//! User Stops and resumes the app could not write to a call folder's `stop_cuts.json`, kept in
//! the queue file instead (decision 101). The call job moves them into the folder before its
//! repair runs the cuts, so no step reads or uploads the folder while a kept mark is out of it.
//! A mark that still does not move holds the job for the owner, as a cut that fails does.

use std::path::Path;

use jiff::Timestamp;
use rusqlite::{TransactionBehavior, params};
use stem_writer::StopMark;

use crate::error::DesktopJobError;
use crate::job::DesktopJob;
use crate::purge_gate::stored_job;
use crate::queue::{DesktopJobQueue, parse_state};

/// Whether a mark waits for the folder's job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKeeping {
    /// The folder's job, queued now or later, moves it into the folder before any read.
    Kept,
    /// The folder's job is done, so nothing would move it. Nothing is kept.
    JobDone,
}

const fn mark_text(mark: StopMark) -> &'static str {
    match mark {
        StopMark::Stop => "stop",
        StopMark::Resume => "resume",
    }
}

fn parse_mark(text: &str) -> Result<StopMark, DesktopJobError> {
    match text {
        "stop" => Ok(StopMark::Stop),
        "resume" => Ok(StopMark::Resume),
        other => Err(DesktopJobError::StopMarkUnreadable {
            text: other.to_owned(),
        }),
    }
}

impl DesktopJobQueue {
    /// Keeps `mark` at `at` for `folder` until the folder's job moves it into the folder. The
    /// same mark kept twice is one row. A folder whose job is done keeps nothing: no run would
    /// move the mark, and its media already left.
    ///
    /// # Errors
    ///
    /// Returns `FolderNotUtf8`, `UnreadableState`, or the database error.
    pub fn keep_stop_mark(
        &self,
        folder: &Path,
        mark: StopMark,
        at: Timestamp,
    ) -> Result<MarkKeeping, DesktopJobError> {
        let folder_text = folder_text(folder)?;
        let mut connection = self.lock();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((job_id, state_text)) = stored_job(&transaction, folder)?
            && matches!(parse_state(job_id, &state_text)?, DesktopJob::Done { .. })
        {
            return Ok(MarkKeeping::JobDone);
        }
        transaction.execute(
            "INSERT OR IGNORE INTO stop_marks (folder, mark, at) VALUES (?1, ?2, ?3)",
            params![folder_text, mark_text(mark), at.to_string()],
        )?;
        transaction.commit()?;
        Ok(MarkKeeping::Kept)
    }

    /// Whether `folder` has a mark the job has not moved into it yet. Until it does, a cut of
    /// the folder runs only at the job's repair, after the move.
    ///
    /// # Errors
    ///
    /// Returns `FolderNotUtf8`, or the database error.
    pub fn has_stop_marks(&self, folder: &Path) -> Result<bool, DesktopJobError> {
        let folder_text = folder_text(folder)?;
        let connection = self.lock();
        let count: i64 = connection.query_row(
            "SELECT count(*) FROM stop_marks WHERE folder = ?1",
            params![folder_text],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// Moves every mark kept for `folder` into its `stop_cuts.json`, and drops each one moved.
    /// Resumes move first, so a move that stops halfway never leaves a Stop in the folder
    /// without the resume after it.
    ///
    /// # Errors
    ///
    /// Returns `StopMarkNotHeld` when a mark cannot be written to the folder,
    /// `StopMarkUnreadable` for a row this build cannot read, `FolderNotUtf8`, or the database
    /// error.
    pub(crate) fn settle_stop_marks(&self, folder: &Path) -> Result<(), DesktopJobError> {
        let folder_text = folder_text(folder)?;
        let rows: Vec<(String, String)> = {
            let connection = self.lock();
            let mut statement = connection.prepare(
                "SELECT mark, at FROM stop_marks WHERE folder = ?1 ORDER BY mark = 'stop', at",
            )?;
            statement
                .query_map(params![folder_text], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (mark_text, at_text) in rows {
            let at: Timestamp =
                at_text
                    .parse()
                    .map_err(|_| DesktopJobError::StopMarkUnreadable {
                        text: at_text.clone(),
                    })?;
            stem_writer::hold_mark(folder, parse_mark(&mark_text)?, at)
                .map_err(DesktopJobError::StopMarkNotHeld)?;
            self.lock().execute(
                "DELETE FROM stop_marks WHERE folder = ?1 AND mark = ?2 AND at = ?3",
                params![folder_text, mark_text, at_text],
            )?;
        }
        Ok(())
    }
}

fn folder_text(folder: &Path) -> Result<&str, DesktopJobError> {
    folder
        .to_str()
        .ok_or_else(|| DesktopJobError::FolderNotUtf8 {
            path: folder.to_path_buf(),
        })
}
