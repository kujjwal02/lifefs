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
    pub known_note_sha256s: Vec<String>,
    pub section_sha256s: BTreeMap<String, String>,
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
    pub hashes: NoteHashes,
    pub status: NoteStatus,
    pub outcome: NoteWriteOutcome,
    pub bytes_written: u64,
    pub pipeline_version: PipelineVersion,
}

/// A render the owner's edits refused. It wrote nothing, so the note's hashes stay.
#[derive(Debug, Clone)]
pub struct RefusedNoteWrite {
    pub meeting: MeetingId,
    pub input_revision: InputRevision,
    pub status: NoteStatus,
    pub pipeline_version: PipelineVersion,
}

/// The hashes a finished write leaves to store.
#[derive(Debug, Clone)]
pub enum NoteHashes {
    /// The whole note was written: its hash joins the known ones, and its sections' hashes
    /// replace the stored ones.
    WholeNote {
        note_sha256: String,
        section_sha256s: BTreeMap<String, String>,
    },
    /// One section was spliced into a note the owner edited. Only that section's hash changes:
    /// the note still counts as edited, so a later whole-note write still refuses the edits.
    OneSection {
        name: String,
        section_sha256: String,
    },
    /// Nothing was written: the owner edited the note and the render changed none of its
    /// sections. The stored hashes stay.
    Kept,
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
    /// The newest render was refused: the owner edited sections it cannot place. The owner
    /// fixes the note and retries, or overwrites the edits (decision 141).
    EditsBlockNote,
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
            Self::EditsBlockNote => "edits_block_note",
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
            "edits_block_note" => Ok(Self::EditsBlockNote),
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
            "SELECT note_path, known_note_sha256s, section_sha256s
             FROM note_projections WHERE meeting_id = $1",
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(StoredNoteProjection {
                note_path: row.note_path,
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

    /// Records a render the owner's edits refused, so the note state reads `edits_block_note`
    /// until a later render on the revision writes.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn record_note_refused_for_edits(&self, refusal: &RefusedNoteWrite) -> Result<()> {
        sqlx::query!(
            "INSERT INTO note_writes (meeting_id, input_revision, note_status, outcome,
                                      bytes_written, pipeline_version)
             VALUES ($1, $2, $3, 'refused_for_edits', 0, $4)",
            refusal.meeting.as_uuid(),
            refusal.input_revision.as_i64(),
            refusal.status.as_str(),
            refusal.pipeline_version.as_str(),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// The note's path and its hashes after a write.
async fn save_projection(connection: &mut PgConnection, write: &NewNoteWrite) -> Result<()> {
    match &write.hashes {
        NoteHashes::WholeNote {
            note_sha256,
            section_sha256s,
        } => save_whole_note(connection, write, note_sha256, section_sha256s).await,
        NoteHashes::OneSection {
            name,
            section_sha256,
        } => save_one_section(connection, write.meeting, name, section_sha256).await,
        NoteHashes::Kept => Ok(()),
    }
}

async fn save_whole_note(
    connection: &mut PgConnection,
    write: &NewNoteWrite,
    note_sha256: &str,
    section_sha256s: &BTreeMap<String, String>,
) -> Result<()> {
    let sections = serde_json::to_value(section_sha256s)?;
    sqlx::query!(
        "INSERT INTO note_projections (meeting_id, note_path, known_note_sha256s,
                                       section_sha256s)
         VALUES ($1, $2, ARRAY[$3], $4)
         ON CONFLICT (meeting_id) DO UPDATE SET
           note_path = EXCLUDED.note_path,
           known_note_sha256s = CASE
             WHEN $3 = ANY(note_projections.known_note_sha256s)
               THEN note_projections.known_note_sha256s
             ELSE array_append(note_projections.known_note_sha256s, $3) END,
           section_sha256s = EXCLUDED.section_sha256s,
           updated_at = now()",
        write.meeting.as_uuid(),
        write.note_path,
        note_sha256,
        sections,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// A one-section write goes to a note a whole-note write made, so the row exists. A missing row
/// means the store lost the note's record, and the write fails as `Corrupt`.
async fn save_one_section(
    connection: &mut PgConnection,
    meeting: MeetingId,
    name: &str,
    section_sha256: &str,
) -> Result<()> {
    let saved = sqlx::query!(
        "UPDATE note_projections
         SET section_sha256s = jsonb_set(section_sha256s, ARRAY[$2], to_jsonb($3::text)),
             updated_at = now()
         WHERE meeting_id = $1",
        meeting.as_uuid(),
        name,
        section_sha256,
    )
    .execute(connection)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(Error::Corrupt {
            field: "note_projections",
        });
    }
    Ok(())
}
