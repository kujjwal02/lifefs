//! Note revisions: append-only texts of a meeting's note. A correction names the revision it
//! read, so two editors cannot overwrite each other.

use jiff::Timestamp;
use lifefs_core::MeetingId;

use crate::{Result, Store};

/// Who wrote a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteRevisionOrigin {
    /// The note as the pipeline rendered it.
    Rendered,
    UserEdit,
    AgentEdit,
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
    RevisionConflict { current_revision: u32 },
    OldTextMissing,
    /// `old_text` occurs more than once, so the place is not known.
    OldTextRepeated { occurrence_count: u32 },
}

impl Store {
    /// The newest revision of the meeting's note.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn current_note_revision(&self, meeting: MeetingId) -> Result<Option<NoteRevision>> {
        let _ = meeting;
        todo!()
    }

    /// Stores the rendered note as revision 1 when the note has no revision, and returns the
    /// newest revision either way.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn seed_note_revision(
        &self,
        meeting: MeetingId,
        rendered_markdown: &str,
    ) -> Result<NoteRevision> {
        let _ = (meeting, rendered_markdown);
        todo!()
    }

    /// Applies one correction as a new revision row, inside one transaction that locks the note.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn correct_note(&self, correction: &NoteCorrection) -> Result<NoteCorrectionOutcome> {
        let _ = correction;
        todo!()
    }
}
