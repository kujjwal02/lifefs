//! The note lifefs owns per captured meeting, each finished write, and the tray's note state.
//! The hashes are hex strings, as the projector makes them.

use std::collections::BTreeMap;

use lifefs_core::{InputRevision, MeetingId, PipelineVersion};

use sqlx::PgConnection;

use crate::{Error, Result, Store};

/// Where the note is and the hashes of lifefs's own writes.
#[derive(Debug, Clone, Default)]
pub struct StoredNoteProjection {
    pub note_path: String,
    pub note_path_title_source: NoteTitleSource,
    pub known_note_sha256s: Vec<String>,
    pub section_sha256s: BTreeMap<String, String>,
}

/// The title a note's file name came from: one the source withheld during a pause (decision 54),
/// or the call's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteTitleSource {
    Withheld,
    #[default]
    Captured,
}

impl NoteTitleSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Withheld => "withheld",
            Self::Captured => "captured",
        }
    }

    pub(crate) fn parse(stored: &str) -> Result<Self> {
        match stored {
            "withheld" => Ok(Self::Withheld),
            "captured" => Ok(Self::Captured),
            _ => Err(Error::Corrupt {
                field: "note_path_title_source",
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteStatus {
    Complete,
    /// The transcript only: the summary failed or did not run (decision 18).
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteWriteOutcome {
    Created,
    Updated,
    Unchanged,
}

impl NoteStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
        }
    }
}

impl NoteWriteOutcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Unchanged => "unchanged",
        }
    }
}

/// One finished render to record.
#[derive(Debug, Clone)]
pub struct NewNoteWrite {
    pub meeting: MeetingId,
    pub input_revision: InputRevision,
    pub note_path: String,
    pub note_path_title_source: NoteTitleSource,
    /// The written note's hash, joined to the known ones, and its sections' hashes.
    pub note_sha256: String,
    pub section_sha256s: BTreeMap<String, String>,
    pub status: NoteStatus,
    pub outcome: NoteWriteOutcome,
    pub bytes_written: u64,
    pub pipeline_version: PipelineVersion,
}

/// The note state the tray shows for a call, on the meeting's current input revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteState {
    NoteReady,
    WritingNote,
    TooShort,
    SummaryFailed,
    /// A step before the note failed, so no note was written.
    NoteFailed,
    /// A person cancelled a job and no chain runs: the meeting waits for their retry, and new
    /// input queues nothing.
    Cancelled,
}

impl NoteState {
    /// The value in the `meeting_note_states` view.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoteReady => "note_ready",
            Self::WritingNote => "writing_note",
            Self::TooShort => "too_short",
            Self::SummaryFailed => "summary_failed",
            Self::NoteFailed => "note_failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) fn parse(stored: &str) -> Result<Self> {
        match stored {
            "note_ready" => Ok(Self::NoteReady),
            "writing_note" => Ok(Self::WritingNote),
            "too_short" => Ok(Self::TooShort),
            "summary_failed" => Ok(Self::SummaryFailed),
            "note_failed" => Ok(Self::NoteFailed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(Error::Corrupt {
                field: "note_state",
            }),
        }
    }
}

impl Store {
    /// The note lifefs wrote for the meeting, if any.
    ///
    /// # Errors
    /// [`Error::Database`] or [`Error::Json`].
    pub async fn note_projection(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<StoredNoteProjection>> {
        let row = sqlx::query!(
            "SELECT note_path, note_path_title_source, known_note_sha256s, section_sha256s
             FROM note_projections WHERE meeting_id = $1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(StoredNoteProjection {
                note_path: row.note_path,
                note_path_title_source: NoteTitleSource::parse(&row.note_path_title_source)?,
                known_note_sha256s: row.known_note_sha256s,
                section_sha256s: serde_json::from_value(row.section_sha256s)?,
            })
        })
        .transpose()
    }

    /// The note paths under `folder` that meetings other than `meeting` hold.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn note_paths_held_by_others(
        &self,
        meeting: MeetingId,
        folder: &str,
    ) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar!(
            "SELECT note_path FROM note_projections
             WHERE meeting_id <> $1 AND starts_with(note_path, $2)",
            meeting.as_uuid(),
            folder,
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Records the hash of a note about to be written, before the write, so a crash between
    /// the write and [`Store::record_note_write`] still leaves the note recognised as lifefs's.
    ///
    /// # Errors
    /// [`Error::Database`], for one when another meeting owns `note_path`.
    pub async fn add_pending_note_sha256(
        &self,
        meeting: MeetingId,
        note_path: &str,
        note_sha256: &str,
    ) -> Result<()> {
        sqlx::query!(
            "INSERT INTO note_projections (meeting_id, note_path, known_note_sha256s)
             VALUES ($1, $2, ARRAY[$3])
             ON CONFLICT (meeting_id) DO UPDATE SET
               known_note_sha256s = CASE
                 WHEN $3 = ANY(note_projections.known_note_sha256s)
                   THEN note_projections.known_note_sha256s
                 ELSE array_append(note_projections.known_note_sha256s, $3) END,
               updated_at = now()",
            meeting.as_uuid(),
            note_path,
            note_sha256,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Records a finished write: the note's hashes and one `note_writes` row.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn record_note_write(&self, write: &NewNoteWrite) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        save_projection(&mut transaction, write).await?;
        sqlx::query!(
            "INSERT INTO note_writes (meeting_id, input_revision, note_status, outcome,
                                      bytes_written, pipeline_version)
             VALUES ($1, $2, $3, $4, $5, $6)",
            write.meeting.as_uuid(),
            write.input_revision.as_i64(),
            write.status.as_str(),
            write.outcome.as_str(),
            i64::try_from(write.bytes_written).unwrap_or(i64::MAX),
            write.pipeline_version.as_str(),
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

/// The note's path, the title it is named from, and its hashes after a write.
async fn save_projection(connection: &mut PgConnection, write: &NewNoteWrite) -> Result<()> {
    let sections = serde_json::to_value(&write.section_sha256s)?;
    sqlx::query!(
        "INSERT INTO note_projections (meeting_id, note_path, known_note_sha256s,
                                       section_sha256s, note_path_title_source)
         VALUES ($1, $2, ARRAY[$3], $4, $5)
         ON CONFLICT (meeting_id) DO UPDATE SET
           note_path = EXCLUDED.note_path,
           note_path_title_source = EXCLUDED.note_path_title_source,
           known_note_sha256s = CASE
             WHEN $3 = ANY(note_projections.known_note_sha256s)
               THEN note_projections.known_note_sha256s
             ELSE array_append(note_projections.known_note_sha256s, $3) END,
           section_sha256s = EXCLUDED.section_sha256s,
           updated_at = now()",
        write.meeting.as_uuid(),
        write.note_path,
        write.note_sha256,
        sections,
        write.note_path_title_source.as_str(),
    )
    .execute(connection)
    .await?;
    Ok(())
}
