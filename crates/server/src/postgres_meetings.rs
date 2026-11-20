//! [`MeetingPort`] over `lifefs_store`'s library and note revisions.

use std::collections::HashSet;

use lifefs_core::MeetingId;
use lifefs_projector::changes_only_section_text;
use lifefs_store::{
    MeetingListQuery, MeetingMedia, NoteCorrection, NoteCorrectionOutcome, NoteRevision,
    NoteRevisionOrigin,
};
use uuid::Uuid;

use crate::mcp::meeting_port::{
    MeetingDetail, MeetingPort, MeetingPortError, MeetingSummary, NoteEdit, NoteView, PAGE_SIZE,
    TranscriptLine,
};
use crate::postgres_store::PostgresStore;
use crate::store_port::StoreError;

impl From<lifefs_store::Error> for MeetingPortError {
    fn from(error: lifefs_store::Error) -> Self {
        match StoreError::from(error) {
            StoreError::Unreachable => Self::Unreachable,
            StoreError::LeaseLost | StoreError::RunTimeOver | StoreError::Internal => {
                Self::Internal
            }
        }
    }
}

fn summary(meeting: lifefs_store::MeetingSummary) -> MeetingSummary {
    let ended_at = meeting.duration_ms.and_then(|duration_ms| {
        let duration_ms = i64::try_from(duration_ms).ok()?;
        meeting
            .started_at
            .checked_add(jiff::SignedDuration::from_millis(duration_ms))
            .ok()
    });
    MeetingSummary {
        id: meeting.id.as_uuid(),
        title: meeting.title.unwrap_or_default(),
        started_at: meeting.started_at,
        ended_at,
    }
}

fn note_view(revision: NoteRevision) -> NoteView {
    NoteView {
        markdown: revision.markdown,
        revision: i64::from(revision.revision),
    }
}

fn page_offset(page: u32) -> u32 {
    page.saturating_mul(PAGE_SIZE)
}

#[async_trait::async_trait]
impl MeetingPort for PostgresStore {
    async fn list_meetings(&self, page: u32) -> Result<Vec<MeetingSummary>, MeetingPortError> {
        let query = MeetingListQuery {
            title_text: None,
            limit: PAGE_SIZE,
            offset: page_offset(page),
        };
        let page = self.0.list_meetings(&query).await?;
        Ok(page.meetings.into_iter().map(summary).collect())
    }

    async fn meeting(&self, id: Uuid) -> Result<MeetingDetail, MeetingPortError> {
        let detail = self
            .0
            .meeting_detail(MeetingId::from_uuid(id))
            .await?
            .ok_or(MeetingPortError::NotFound)?;
        let media_state = match detail.media {
            MeetingMedia::Untracked => None,
            MeetingMedia::Tracked(state) => Some(state.to_string()),
        };
        let summary = summary(detail.summary);
        Ok(MeetingDetail {
            id: summary.id,
            title: summary.title,
            started_at: summary.started_at,
            ended_at: summary.ended_at,
            attendees: detail.attendee_names,
            media_state,
        })
    }

    async fn transcript(
        &self,
        id: Uuid,
        page: u32,
    ) -> Result<Vec<TranscriptLine>, MeetingPortError> {
        let page = self
            .0
            .transcript_page(MeetingId::from_uuid(id), page_offset(page), PAGE_SIZE)
            .await?
            .ok_or(MeetingPortError::NotFound)?;
        Ok(page
            .lines
            .into_iter()
            .map(|line| TranscriptLine {
                seq: i64::from(line.seq),
                speaker: line.speaker,
                start_ms: i64::try_from(line.start_ms).unwrap_or(i64::MAX),
                text: line.text,
            })
            .collect())
    }

    async fn note(&self, id: Uuid) -> Result<NoteView, MeetingPortError> {
        self.0
            .current_note_revision(MeetingId::from_uuid(id))
            .await?
            .map(note_view)
            .ok_or(MeetingPortError::NotFound)
    }

    async fn edit_note(&self, id: Uuid, edit: &NoteEdit) -> Result<NoteView, MeetingPortError> {
        let correction = NoteCorrection {
            meeting: MeetingId::from_uuid(id),
            expected_revision: u32::try_from(edit.expected_revision)
                .map_err(|_| MeetingPortError::Conflict)?,
            old_text: edit.old_text.clone(),
            new_text: edit.new_text.clone(),
            origin: NoteRevisionOrigin::AgentEdit,
        };
        match self
            .0
            .correct_note(&correction, &changes_only_section_text)
            .await?
        {
            NoteCorrectionOutcome::Saved(revision) => Ok(note_view(revision)),
            NoteCorrectionOutcome::NoNote => Err(MeetingPortError::NotFound),
            NoteCorrectionOutcome::RevisionConflict { .. }
            | NoteCorrectionOutcome::OldTextMissing
            | NoteCorrectionOutcome::OldTextRepeated { .. }
            | NoteCorrectionOutcome::BreaksNoteShape => Err(MeetingPortError::Conflict),
        }
    }

    async fn stored_transcript_lines(
        &self,
        lines: &[(Uuid, i64)],
    ) -> Result<HashSet<(Uuid, i64)>, MeetingPortError> {
        // A seq outside u32 names no stored line, so it is left out of the query.
        let cited: Vec<(MeetingId, u32)> = lines
            .iter()
            .filter_map(|(id, seq)| Some((MeetingId::from_uuid(*id), u32::try_from(*seq).ok()?)))
            .collect();
        let stored = self.0.stored_transcript_lines(&cited).await?;
        Ok(stored
            .into_iter()
            .map(|(meeting, seq)| (meeting.as_uuid(), i64::from(seq)))
            .collect())
    }
}
