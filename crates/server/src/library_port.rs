//! What the library routes, the MCP tools and Ask need from the meeting library, and nothing
//! more. [`crate::postgres_meetings`] implements it over `lifefs_store`. Plain data types come
//! from `lifefs-store` as they are.

use std::collections::HashSet;

use lifefs_core::{CallFolderName, MeetingId};
use lifefs_extraction::StandingNotes;
use lifefs_store::{
    ImportedRecording, MeetingDeletion, MeetingDetail, MeetingListPage, MeetingListQuery,
    MeetingRestoreOutcome, NewProjectionFile, NoteCorrection, NoteCorrectionOutcome, NoteHit,
    NoteRevision, OwnerNotes, OwnerNotesSave, OwnerNotesSaveOutcome, ProjectionFile, SearchQuery,
    StaleCorrection, TranscriptPage, UserTitleOutcome,
};

/// Why a library call failed. The caller maps it and logs [`LibraryError::kind`]; no store
/// message reaches a client or a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LibraryError {
    #[error("the database cannot be reached")]
    Unreachable,
    #[error("the store failed")]
    Internal,
}

impl LibraryError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Unreachable => "store_unreachable",
            Self::Internal => "store_internal",
        }
    }
}

/// A meeting's note as both transports read it.
#[derive(Debug, Clone)]
pub enum CurrentNote {
    /// The meeting is unknown or deleted.
    NoMeeting,
    /// The meeting has no stored revision and no readable rendered file.
    NoNote,
    Revision(NoteRevision),
}

#[async_trait::async_trait]
pub trait MeetingLibrary: Send + Sync + 'static {
    /// Newest first. Deleted meetings are left out.
    async fn list_meetings(
        &self,
        query: &MeetingListQuery,
    ) -> Result<MeetingListPage, LibraryError>;

    /// `None` for an unknown or deleted meeting.
    async fn meeting_detail(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingDetail>, LibraryError>;

    async fn meeting_of_call_folder(
        &self,
        folder: &CallFolderName,
    ) -> Result<Option<MeetingId>, LibraryError>;

    /// An imported meeting's recording from the import's media index. `None` for an unknown,
    /// deleted or captured meeting, and for one whose index lists no playable file.
    async fn imported_recording(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ImportedRecording>, LibraryError>;

    /// Lines from `seq` `offset`, in seq order. `None` for an unknown or deleted meeting.
    async fn transcript_page(
        &self,
        meeting: MeetingId,
        offset: u32,
        limit: u32,
    ) -> Result<Option<TranscriptPage>, LibraryError>;

    /// Which of the cited `(meeting, seq)` lines exist, checked in one query. A deleted
    /// meeting has none.
    async fn stored_transcript_lines(
        &self,
        lines: &[(MeetingId, u32)],
    ) -> Result<HashSet<(MeetingId, u32)>, LibraryError>;

    /// `None` when the meeting is unknown or already deleted.
    async fn delete_meeting(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingDeletion>, LibraryError>;

    /// `None` when the meeting is unknown or not deleted.
    async fn restore_meeting(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingRestoreOutcome>, LibraryError>;

    /// The owner's title. The note shows it from a render the store queues.
    async fn set_user_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<UserTitleOutcome, LibraryError>;

    /// The newest revision of the note. A note that exists only as the rendered file is stored
    /// as revision 1 first, so every reader and editor sees the same revision number.
    async fn current_note(&self, meeting: MeetingId) -> Result<CurrentNote, LibraryError>;

    /// One replacement, checked against every note edit rule, stored as the next revision.
    async fn correct_note(
        &self,
        correction: &NoteCorrection,
    ) -> Result<NoteCorrectionOutcome, LibraryError>;

    /// Corrections the newest render could not replay, oldest first.
    async fn stale_note_corrections(
        &self,
        meeting: MeetingId,
    ) -> Result<Vec<StaleCorrection>, LibraryError>;

    async fn record_projection_file(
        &self,
        file: &NewProjectionFile,
    ) -> Result<ProjectionFile, LibraryError>;

    /// The extracted notes the meeting shows now. The caller checks the meeting exists first.
    async fn standing_notes(&self, meeting: MeetingId) -> Result<StandingNotes, LibraryError>;

    /// The newest revision of the owner's own notes. `None` when there is none or the meeting
    /// is deleted.
    async fn owner_notes(&self, meeting: MeetingId) -> Result<Option<OwnerNotes>, LibraryError>;

    /// The owner's notes as the next revision, when the editor read the newest one.
    async fn save_owner_notes(
        &self,
        save: &OwnerNotesSave,
    ) -> Result<OwnerNotesSaveOutcome, LibraryError>;

    /// How many corrections the owner made to the meeting's vault note. Agent edits and render
    /// replays are not counted.
    async fn earlier_note_edit_count(&self, meeting: MeetingId) -> Result<u32, LibraryError>;

    /// Full-text hits in the newest revision of each note.
    async fn search_notes(&self, query: &SearchQuery) -> Result<Vec<NoteHit>, LibraryError>;
}
