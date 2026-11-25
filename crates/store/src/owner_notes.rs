//! The owner's own notes on a meeting: append-only revisions of free markdown. A save names the
//! revision it read and takes the next one in a single statement, so two writers cannot both win.
//! The vault note shows the newest revision, so a save queues the note's render again.

use jiff::Timestamp;
use lifefs_core::MeetingId;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::meeting_pipeline::rerender_note_in;
use crate::{Error, NoteRevisionOrigin, Result, Store, clock};

/// Most characters in one save of the owner's notes.
pub const MAX_OWNER_NOTES_CHARS: usize = 100_000;

/// One saved revision of the owner's notes.
#[derive(Debug, Clone)]
pub struct OwnerNotes {
    pub meeting: MeetingId,
    /// From 1, one more per save.
    pub revision: u32,
    /// Blank when the owner cleared the notes.
    pub markdown: String,
    pub written_at: Timestamp,
}

/// A save of the whole notes text. [`Store::save_owner_notes`] checks every rule.
#[derive(Debug, Clone)]
pub struct OwnerNotesSave {
    pub meeting: MeetingId,
    /// The revision the editor read. `0` when the meeting had none.
    pub expected_revision: u32,
    pub markdown: String,
}

/// What a save did. Only `Saved` wrote a row.
#[derive(Debug, Clone)]
pub enum OwnerNotesSaveOutcome {
    Saved(OwnerNotes),
    /// Another save landed first. `0` when the meeting has no saved revision.
    RevisionConflict {
        current_revision: u32,
    },
    /// The meeting is unknown or deleted.
    NoMeeting,
    Refused(OwnerNotesFault),
}

/// Why a save is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerNotesFault {
    /// `markdown` holds more than [`MAX_OWNER_NOTES_CHARS`] characters.
    TooLong,
    /// `markdown` equals the newest revision, or is empty when there is none.
    Unchanged,
}

impl Store {
    /// The newest revision of the owner's notes. `None` when there is none or the meeting is
    /// deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`], [`crate::Error::Corrupt`].
    pub async fn owner_notes(&self, meeting: MeetingId) -> Result<Option<OwnerNotes>> {
        let mut connection = self.pool.acquire().await?;
        newest(&mut connection, meeting.as_uuid()).await
    }

    /// Stores the notes as the next revision when `expected_revision` is still the newest, and
    /// queues the meeting's note render again in the same transaction, because the vault note
    /// shows Your notes. The insert checks the meeting, the revision and the text in one
    /// statement; when it writes nothing, a second read names the cause.
    ///
    /// # Errors
    /// [`crate::Error::Database`], [`crate::Error::Corrupt`], and a refused job transition from
    /// the render it queues again.
    pub async fn save_owner_notes(&self, save: &OwnerNotesSave) -> Result<OwnerNotesSaveOutcome> {
        if save.markdown.chars().count() > MAX_OWNER_NOTES_CHARS {
            return Ok(OwnerNotesSaveOutcome::Refused(OwnerNotesFault::TooLong));
        }
        let id = save.meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        // The render queue locks the meeting row; taking it before the insert's foreign-key lock
        // keeps every writer in one lock order.
        let meeting_row =
            sqlx::query_scalar!("SELECT id FROM meetings WHERE id = $1 FOR UPDATE", id)
                .fetch_optional(&mut *transaction)
                .await?;
        if meeting_row.is_none() {
            return Ok(OwnerNotesSaveOutcome::NoMeeting);
        }
        // No stored revision can be this large, so the save can only be a conflict.
        let next_revision = save
            .expected_revision
            .checked_add(1)
            .and_then(|next| i32::try_from(next).ok());
        if let Some(next_revision) = next_revision {
            // The primary key turns a racing save of the same revision into zero rows.
            let row = sqlx::query!(
                "INSERT INTO owner_notes (meeting_id, revision, markdown)
                 SELECT $1, $2, $3
                 WHERE EXISTS (SELECT 1 FROM meetings m WHERE m.id = $1)
                   AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
                   AND COALESCE((SELECT max(o.revision) FROM owner_notes o
                                 WHERE o.meeting_id = $1), 0) = $2 - 1
                   AND COALESCE((SELECT o.markdown FROM owner_notes o WHERE o.meeting_id = $1
                                 ORDER BY o.revision DESC LIMIT 1), '') <> $3
                 ON CONFLICT (meeting_id, revision) DO NOTHING
                 RETURNING written_at",
                id,
                next_revision,
                save.markdown,
            )
            .fetch_optional(&mut *transaction)
            .await?;
            if let Some(row) = row {
                let saved = OwnerNotes {
                    meeting: save.meeting,
                    revision: u32::try_from(next_revision)
                        .map_err(|_| Error::Corrupt { field: "revision" })?,
                    markdown: save.markdown.clone(),
                    written_at: clock::from_db(row.written_at, "written_at")?,
                };
                rerender_note_in(&mut transaction, save.meeting).await?;
                transaction.commit().await?;
                return Ok(OwnerNotesSaveOutcome::Saved(saved));
            }
        }
        unsaved_cause(&mut transaction, save).await
    }

    /// How many corrections the owner made to the meeting's vault note through the note edit
    /// route. An agent's edits are not counted, and neither are the revisions a render adds when
    /// it replays a correction: each correction counts once.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn earlier_note_edit_count(&self, meeting: MeetingId) -> Result<u32> {
        let edit_count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "edit_count!" FROM note_corrections c
               JOIN note_revisions r ON r.meeting_id = c.meeting_id AND r.revision = c.revision
               WHERE c.meeting_id = $1 AND r.origin = $2"#,
            meeting.as_uuid(),
            NoteRevisionOrigin::UserEdit.as_str(),
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(u32::try_from(edit_count).unwrap_or(u32::MAX))
    }
}

/// Why a save wrote no row: the meeting is gone, another save landed, or the text is the same.
async fn unsaved_cause(
    connection: &mut PgConnection,
    save: &OwnerNotesSave,
) -> Result<OwnerNotesSaveOutcome> {
    let id = save.meeting.as_uuid();
    let is_live = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM meetings m WHERE m.id = $1)
             AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
             AS "is_live!""#,
        id,
    )
    .fetch_one(&mut *connection)
    .await?;
    if !is_live {
        return Ok(OwnerNotesSaveOutcome::NoMeeting);
    }
    let current_revision = newest(connection, id)
        .await?
        .map_or(0, |current| current.revision);
    if current_revision == save.expected_revision {
        Ok(OwnerNotesSaveOutcome::Refused(OwnerNotesFault::Unchanged))
    } else {
        Ok(OwnerNotesSaveOutcome::RevisionConflict { current_revision })
    }
}

/// The newest revision, `None` when there is none or the meeting is deleted.
async fn newest(connection: &mut PgConnection, meeting: Uuid) -> Result<Option<OwnerNotes>> {
    let row = sqlx::query!(
        "SELECT revision, markdown, written_at FROM owner_notes
         WHERE meeting_id = $1
           AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
         ORDER BY revision DESC LIMIT 1",
        meeting,
    )
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        Ok(OwnerNotes {
            meeting: MeetingId::from_uuid(meeting),
            revision: u32::try_from(row.revision)
                .map_err(|_| Error::Corrupt { field: "revision" })?,
            markdown: row.markdown,
            written_at: clock::from_db(row.written_at, "written_at")?,
        })
    })
    .transpose()
}
