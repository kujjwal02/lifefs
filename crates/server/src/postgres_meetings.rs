//! [`MeetingLibrary`] over `lifefs_store`'s library, note revisions and note search.

use std::collections::HashSet;

use lifefs_core::{CallFolderName, MeetingId};
use lifefs_extraction::{StandingNotes, StoredExtractionError};
use lifefs_projector::changes_only_section_text;
use lifefs_store::{
    ImportedRecording, MeetingDeletion, MeetingDetail, MeetingListPage, MeetingListQuery,
    MeetingRestoreOutcome, NewProjectionFile, NoteCorrection, NoteCorrectionOutcome, NoteHit,
    OwnerNotes, OwnerNotesSave, OwnerNotesSaveOutcome, ProjectionFile, SearchQuery,
    StaleCorrection, TranscriptPage, UserTitleOutcome,
};

use crate::library_port::{CurrentNote, LibraryError, MeetingLibrary};
use crate::postgres_store::PostgresStore;
use crate::store_port::StoreError;

impl From<lifefs_store::Error> for LibraryError {
    fn from(error: lifefs_store::Error) -> Self {
        match StoreError::from(error) {
            StoreError::Unreachable => Self::Unreachable,
            StoreError::LeaseLost | StoreError::RunTimeOver | StoreError::Internal => {
                Self::Internal
            }
        }
    }
}

/// The client gets a typed internal error that names no row; the log names the one stored run
/// that no longer parses, so a single corrupt row is findable.
fn extraction_failure(error: StoredExtractionError) -> LibraryError {
    match error {
        StoredExtractionError::Store(error) => error.into(),
        StoredExtractionError::Shape { id } => {
            tracing::error!(
                extraction.id = id,
                error.kind = "extraction_shape",
                "stored extraction does not parse"
            );
            LibraryError::Internal
        }
    }
}

#[async_trait::async_trait]
impl MeetingLibrary for PostgresStore {
    async fn list_meetings(
        &self,
        query: &MeetingListQuery,
    ) -> Result<MeetingListPage, LibraryError> {
        Ok(self.0.list_meetings(query).await?)
    }

    async fn meeting_detail(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingDetail>, LibraryError> {
        Ok(self.0.meeting_detail(meeting).await?)
    }

    async fn meeting_of_call_folder(
        &self,
        folder: &CallFolderName,
    ) -> Result<Option<MeetingId>, LibraryError> {
        Ok(self.0.meeting_of_call_folder(folder).await?)
    }

    async fn imported_recording(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<ImportedRecording>, LibraryError> {
        Ok(self.0.imported_recording(meeting).await?)
    }

    async fn transcript_page(
        &self,
        meeting: MeetingId,
        offset: u32,
        limit: u32,
    ) -> Result<Option<TranscriptPage>, LibraryError> {
        Ok(self.0.transcript_page(meeting, offset, limit).await?)
    }

    async fn stored_transcript_lines(
        &self,
        lines: &[(MeetingId, u32)],
    ) -> Result<HashSet<(MeetingId, u32)>, LibraryError> {
        Ok(self.0.stored_transcript_lines(lines).await?)
    }

    async fn delete_meeting(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingDeletion>, LibraryError> {
        Ok(self.0.delete_meeting(meeting).await?)
    }

    async fn restore_meeting(
        &self,
        meeting: MeetingId,
    ) -> Result<Option<MeetingRestoreOutcome>, LibraryError> {
        Ok(self.0.restore_meeting(meeting).await?)
    }

    async fn set_user_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<UserTitleOutcome, LibraryError> {
        Ok(self.0.store_user_title(meeting, title).await?)
    }

    async fn current_note(&self, meeting: MeetingId) -> Result<CurrentNote, LibraryError> {
        let Some(detail) = self.0.meeting_detail(meeting).await? else {
            return Ok(CurrentNote::NoMeeting);
        };
        if let Some(stored) = self.0.current_note_revision(meeting).await? {
            return Ok(CurrentNote::Revision(stored));
        }
        let Some(note_path) = detail.note_path else {
            return Ok(CurrentNote::NoNote);
        };
        // A missing or unreadable file is a meeting with no note yet.
        let Ok(rendered) = tokio::fs::read_to_string(note_path).await else {
            return Ok(CurrentNote::NoNote);
        };
        match self.0.seed_note_revision(meeting, &rendered).await {
            Ok(seeded) => Ok(CurrentNote::Revision(seeded)),
            // Deleted between the two reads.
            Err(lifefs_store::Error::MeetingNotFound(_)) => Ok(CurrentNote::NoMeeting),
            Err(error) => Err(error.into()),
        }
    }

    async fn correct_note(
        &self,
        correction: &NoteCorrection,
    ) -> Result<NoteCorrectionOutcome, LibraryError> {
        Ok(self
            .0
            .correct_note(correction, &changes_only_section_text)
            .await?)
    }

    async fn stale_note_corrections(
        &self,
        meeting: MeetingId,
    ) -> Result<Vec<StaleCorrection>, LibraryError> {
        Ok(self.0.stale_note_corrections(meeting).await?)
    }

    async fn record_projection_file(
        &self,
        file: &NewProjectionFile,
    ) -> Result<ProjectionFile, LibraryError> {
        Ok(self.0.record_projection_file(file).await?)
    }

    async fn standing_notes(&self, meeting: MeetingId) -> Result<StandingNotes, LibraryError> {
        lifefs_extraction::standing_notes(&self.0, meeting)
            .await
            .map_err(extraction_failure)
    }

    async fn owner_notes(&self, meeting: MeetingId) -> Result<Option<OwnerNotes>, LibraryError> {
        Ok(self.0.owner_notes(meeting).await?)
    }

    async fn save_owner_notes(
        &self,
        save: &OwnerNotesSave,
    ) -> Result<OwnerNotesSaveOutcome, LibraryError> {
        Ok(self.0.save_owner_notes(save).await?)
    }

    async fn earlier_note_edit_count(&self, meeting: MeetingId) -> Result<u32, LibraryError> {
        Ok(self.0.earlier_note_edit_count(meeting).await?)
    }

    async fn search_notes(&self, query: &SearchQuery) -> Result<Vec<NoteHit>, LibraryError> {
        Ok(self.0.search_notes(query).await?)
    }
}
