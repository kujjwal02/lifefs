//! Note revisions: append-only texts of a meeting's note. A correction names the revision it
//! read, so two editors cannot overwrite each other. A render appends a `rendered` revision and
//! replays the stored corrections on it (decision 76), in [`replay`].

use jiff::Timestamp;
use lifefs_core::MeetingId;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Error, Result, Store, clock};

mod replay;

pub use replay::{
    RenderedNote, RenderedNoteOutcome, StaleCorrection, StaleReason, StoredCorrection,
    reapply_corrections,
};

/// The note format's rule for a correction: given the note before and after it, whether the
/// note keeps its shape. The projector owns the format, so the caller passes its rule.
pub type KeepsNoteShape = dyn Fn(&str, &str) -> bool + Sync;

/// Who wrote a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteRevisionOrigin {
    /// The note as the pipeline rendered it.
    Rendered,
    UserEdit,
    AgentEdit,
}

impl NoteRevisionOrigin {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Rendered => "rendered",
            Self::UserEdit => "user_edit",
            Self::AgentEdit => "agent_edit",
        }
    }

    pub(crate) fn parse(stored: &str) -> Result<Self> {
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

/// Most characters in a correction's `old_text` or `new_text`.
pub const MAX_CORRECTION_TEXT_CHARS: usize = 20_000;

/// One replacement in a note: `old_text` must occur exactly once in the revision the editor read.
/// [`Store::correct_note`] checks every rule, so each transport takes the texts as sent.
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
    /// The replacement would change the note's shape, such as text outside its sections.
    BreaksNoteShape,
    /// The replacement would leave a note of whitespace only, which no later edit could anchor.
    LeavesNoteBlank,
    /// The correction itself breaks a rule. Nothing was read.
    Refused(CorrectionFault),
}

/// Why a correction is refused before the note is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrectionFault {
    OldTextEmpty,
    /// `new_text` equals `old_text`.
    Unchanged,
    /// `old_text` or `new_text` holds more than [`MAX_CORRECTION_TEXT_CHARS`] characters.
    TooLong,
}

impl NoteCorrection {
    fn fault(&self) -> Option<CorrectionFault> {
        let is_too_long = |text: &str| text.chars().count() > MAX_CORRECTION_TEXT_CHARS;
        if self.old_text.is_empty() {
            Some(CorrectionFault::OldTextEmpty)
        } else if self.old_text == self.new_text {
            Some(CorrectionFault::Unchanged)
        } else if is_too_long(&self.old_text) || is_too_long(&self.new_text) {
            Some(CorrectionFault::TooLong)
        } else {
            None
        }
    }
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
        // The note lock orders the seed with a render's revisions, which pick the next number.
        let mut transaction = self.pool.begin().await?;
        lock_note(&mut transaction, meeting).await?;
        sqlx::query(
            "INSERT INTO note_revisions (meeting_id, revision, origin, markdown)
             SELECT $1, 1, 'rendered', $2
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = $1)
             ON CONFLICT (meeting_id, revision) DO NOTHING",
        )
        .bind(meeting.as_uuid())
        .bind(rendered_markdown)
        .execute(&mut *transaction)
        .await?;
        let seeded = newest(&mut transaction, meeting.as_uuid())
            .await?
            .ok_or(Error::MeetingNotFound(meeting))?;
        transaction.commit().await?;
        Ok(seeded)
    }

    /// Applies one correction as a new revision row, inside one transaction that locks the note.
    /// A deleted meeting's note reads as `NoNote`. A correction that breaks a rule of its own is
    /// `Refused` before any read.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn correct_note(
        &self,
        correction: &NoteCorrection,
        keeps_shape: &KeepsNoteShape,
    ) -> Result<NoteCorrectionOutcome> {
        if let Some(fault) = correction.fault() {
            return Ok(NoteCorrectionOutcome::Refused(fault));
        }
        let id = correction.meeting.as_uuid();
        let mut transaction = self.pool.begin().await?;
        lock_note(&mut transaction, correction.meeting).await?;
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
        // Before the shape rule, which refuses a blank note too but names the wrong cause.
        if markdown.trim().is_empty() {
            return Ok(NoteCorrectionOutcome::LeavesNoteBlank);
        }
        if !keeps_shape(&current.markdown, &markdown) {
            return Ok(NoteCorrectionOutcome::BreaksNoteShape);
        }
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
        // The texts let a later render replay the correction on the new note.
        sqlx::query(
            "INSERT INTO note_corrections (meeting_id, revision, old_text, new_text)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(next_revision)
        .bind(&correction.old_text)
        .bind(&correction.new_text)
        .execute(&mut *transaction)
        .await?;
        let saved = newest(&mut transaction, id).await?;
        transaction.commit().await?;
        saved
            .map(NoteCorrectionOutcome::Saved)
            .ok_or(Error::Corrupt { field: "revision" })
    }
}

/// Makes two writes of one note run one after the other: an edit and a render each read the
/// newest revision, and that read holds until their insert commits.
pub(super) async fn lock_note(connection: &mut PgConnection, meeting: MeetingId) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))")
        .bind(meeting.as_uuid())
        .execute(connection)
        .await?;
    Ok(())
}

/// The newest revision, `None` when the note has none or the meeting is deleted. Every read and
/// the correction's check go through here, so no caller reads or edits a deleted meeting's note.
pub(super) async fn newest(
    connection: &mut PgConnection,
    meeting: Uuid,
) -> Result<Option<NoteRevision>> {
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

pub(super) enum Replacement {
    Done(String),
    Missing,
    Repeated { occurrence_count: u32 },
}

/// Replaces `old_text` only when it occurs once: with two places the editor's intent is unknown.
pub(super) fn replaced_once(markdown: &str, old_text: &str, new_text: &str) -> Replacement {
    let occurrence_count = u32::try_from(markdown.matches(old_text).count()).unwrap_or(u32::MAX);
    match occurrence_count {
        0 => Replacement::Missing,
        1 => Replacement::Done(markdown.replacen(old_text, new_text, 1)),
        _ => Replacement::Repeated { occurrence_count },
    }
}
