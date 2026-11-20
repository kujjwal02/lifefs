//! Note revisions: append-only texts of a meeting's note. A correction names the revision it
//! read, so two editors cannot overwrite each other.

use jiff::Timestamp;
use lifefs_core::MeetingId;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

/// Who wrote a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteRevisionOrigin {
    /// The note as the pipeline rendered it.
    Rendered,
    UserEdit,
    AgentEdit,
}

impl NoteRevisionOrigin {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Rendered => "rendered",
            Self::UserEdit => "user_edit",
            Self::AgentEdit => "agent_edit",
        }
    }

    fn parse(stored: &str) -> Result<Self> {
        match stored {
            "rendered" => Ok(Self::Rendered),
            "user_edit" => Ok(Self::UserEdit),
            "agent_edit" => Ok(Self::AgentEdit),
            _ => Err(Error::Corrupt { field: "origin" }),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NoteRevision {
    pub meeting: MeetingId,
    /// From 1, one more per correction.
    pub revision: u32,
    pub origin: NoteRevisionOrigin,
    pub markdown: String,
    pub made_at: Timestamp,
}

/// One replacement in a note: `old_text` must occur exactly once in the revision the editor read.
#[derive(Debug, Clone)]
pub struct NoteCorrection {
    pub meeting: MeetingId,
    pub expected_revision: u32,
    pub old_text: String,
    pub new_text: String,
    pub origin: NoteRevisionOrigin,
}

/// What a correction did. Only `Saved` wrote a row.
#[derive(Debug, Clone)]
pub enum NoteCorrectionOutcome {
    Saved(NoteRevision),
    /// The note has no stored revision.
    NoNote,
    /// Another edit landed first.
    RevisionConflict {
        current_revision: u32,
    },
    OldTextMissing,
    /// `old_text` occurs more than once, so the place is not known.
    OldTextRepeated {
        occurrence_count: u32,
    },
}

impl Store {
    /// The newest revision of the meeting's note. `None` for a deleted meeting.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn current_note_revision(&self, meeting: MeetingId) -> Result<Option<NoteRevision>> {
        let mut connection = self.pool.acquire().await?;
        newest(&mut connection, meeting.as_uuid()).await
    }

    /// Stores the rendered note as revision 1 when the note has no revision, and returns the
    /// newest revision either way.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`] for a deleted meeting, [`crate::Error::Database`].
    pub async fn seed_note_revision(
        &self,
        meeting: MeetingId,
        rendered_markdown: &str,
    ) -> Result<NoteRevision> {
        let mut connection = self.pool.acquire().await?;
        sqlx::query(
            "INSERT INTO note_revisions (meeting_id, revision, origin, markdown)
             SELECT $1, 1, 'rendered', $2
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
             ON CONFLICT (meeting_id, revision) DO NOTHING",
        )
        .bind(meeting.as_uuid())
        .bind(rendered_markdown)
        .execute(&mut *connection)
        .await?;
        newest(&mut connection, meeting.as_uuid())
            .await?
            .ok_or(Error::MeetingNotFound(meeting))
    }

    /// Applies one correction as a new revision row, inside one transaction that locks the note.
    /// A deleted meeting's note reads as `NoNote`.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn correct_note(&self, correction: &NoteCorrection) -> Result<NoteCorrectionOutcome> {
        let id = correction.meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        // Two edits of one note run one after the other, so the revision check below holds until
        // the insert commits.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        let Some(current) = newest(&mut transaction, id).await? else {
            return Ok(NoteCorrectionOutcome::NoNote);
        };
        if current.revision != correction.expected_revision {
            return Ok(NoteCorrectionOutcome::RevisionConflict {
                current_revision: current.revision,
            });
        }
        let markdown = match replaced_once(
            &current.markdown,
            &correction.old_text,
            &correction.new_text,
        ) {
            Replacement::Done(markdown) => markdown,
            Replacement::Missing => return Ok(NoteCorrectionOutcome::OldTextMissing),
            Replacement::Repeated { occurrence_count } => {
                return Ok(NoteCorrectionOutcome::OldTextRepeated { occurrence_count });
            }
        };
        let next_revision = i32::try_from(current.revision + 1)
            .map_err(|_| Error::Corrupt { field: "revision" })?;
        sqlx::query(
            "INSERT INTO note_revisions (meeting_id, revision, origin, markdown)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(next_revision)
        .bind(correction.origin.as_str())
        .bind(&markdown)
        .execute(&mut *transaction)
        .await?;
        let saved = newest(&mut transaction, id).await?;
        transaction.commit().await?;
        saved
            .map(NoteCorrectionOutcome::Saved)
            .ok_or(Error::Corrupt { field: "revision" })
    }
}

/// The newest revision, `None` when the note has none or the meeting is deleted. Every read and
/// the correction's check go through here, so no caller reads or edits a deleted meeting's note.
async fn newest(connection: &mut PgConnection, meeting: Uuid) -> Result<Option<NoteRevision>> {
    let row = sqlx::query(
        "SELECT revision, origin, markdown, made_at FROM note_revisions
         WHERE meeting_id = $1
           AND NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
         ORDER BY revision DESC LIMIT 1",
    )
    .bind(meeting)
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        let revision: i32 = row.try_get("revision")?;
        let origin: String = row.try_get("origin")?;
        let made_at: OffsetDateTime = row.try_get("made_at")?;
        Ok(NoteRevision {
            meeting: MeetingId::from_uuid(meeting),
            revision: u32::try_from(revision).map_err(|_| Error::Corrupt { field: "revision" })?,
            origin: NoteRevisionOrigin::parse(&origin)?,
            markdown: row.try_get("markdown")?,
            made_at: clock::from_db(made_at, "made_at")?,
        })
    })
    .transpose()
}

enum Replacement {
    Done(String),
    Missing,
    Repeated { occurrence_count: u32 },
}

/// Replaces `old_text` only when it occurs once: with two places the editor's intent is unknown.
fn replaced_once(markdown: &str, old_text: &str, new_text: &str) -> Replacement {
    let occurrence_count = u32::try_from(markdown.matches(old_text).count()).unwrap_or(u32::MAX);
    match occurrence_count {
        0 => Replacement::Missing,
        1 => Replacement::Done(markdown.replacen(old_text, new_text, 1)),
        _ => Replacement::Repeated { occurrence_count },
    }
}
