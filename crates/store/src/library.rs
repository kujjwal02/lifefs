//! The meeting library: the list, one meeting, its transcript pages and its deletion. Every read
//! hides a deleted meeting.

use jiff::Timestamp;
use lifefs_core::{CallMedia, MeetingId, SourceKind};

use crate::{Result, Store};

/// Who gave a meeting its title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingTitleSource {
    /// The source or the calendar event.
    Captured,
    /// A model wrote it for an untitled call.
    Generated,
    /// The owner typed it. No later step replaces it.
    User,
}

/// Which meetings a list call returns, newest first.
#[derive(Debug, Clone)]
pub struct MeetingListQuery {
    /// Keeps meetings whose title holds this text, any case. `None` keeps all.
    pub title_text: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

/// The media files of the call behind a meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingMedia {
    /// No media row: an imported meeting, or a call whose finalize has not reported.
    Untracked,
    Tracked(CallMedia),
}

#[derive(Debug, Clone)]
pub struct MeetingSummary {
    pub id: MeetingId,
    pub source_kind: SourceKind,
    pub title: Option<String>,
    pub title_source: MeetingTitleSource,
    pub started_at: Timestamp,
    /// `None` until a transcript exists.
    pub duration_ms: Option<u64>,
    pub segment_count: Option<u32>,
    /// The newest note revision, `None` when the note has none stored.
    pub note_revision: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MeetingListPage {
    pub meetings: Vec<MeetingSummary>,
    /// Meetings that match the query, over every page.
    pub total_count: u64,
}

#[derive(Debug, Clone)]
pub struct MeetingDetail {
    pub summary: MeetingSummary,
    /// Names the call app showed, then calendar invitees it did not show.
    pub attendee_names: Vec<String>,
    /// The note file lifefs wrote, when one exists.
    pub note_path: Option<String>,
    pub media: MeetingMedia,
}

/// One transcript segment. `seq` is its index in the meeting's current transcript, from 0.
#[derive(Debug, Clone)]
pub struct TranscriptLine {
    pub seq: u32,
    pub speaker: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct TranscriptPage {
    pub lines: Vec<TranscriptLine>,
    /// Lines in the whole transcript.
    pub total_lines: u32,
}

/// What a delete request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingDeletion {
    Deleted,
    /// The call behind the meeting has not ended. Nothing changed.
    RefusedLive,
}

impl Store {
    /// Lists meetings, newest first.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn list_meetings(&self, query: &MeetingListQuery) -> Result<MeetingListPage> {
        let _ = query;
        todo!()
    }

    /// One meeting, `None` when it is unknown or deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn meeting_detail(&self, meeting: MeetingId) -> Result<Option<MeetingDetail>> {
        let _ = meeting;
        todo!()
    }

    /// Lines `offset..offset + limit` of the meeting's current transcript. `None` when the
    /// meeting is unknown or deleted; an empty page when it has no transcript yet.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_page(
        &self,
        meeting: MeetingId,
        offset: u32,
        limit: u32,
    ) -> Result<Option<TranscriptPage>> {
        let _ = (meeting, offset, limit);
        todo!()
    }

    /// Whether transcript line `seq` exists, for a citation check.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn transcript_line_exists(&self, meeting: MeetingId, seq: u32) -> Result<bool> {
        let _ = (meeting, seq);
        todo!()
    }

    /// Hides the meeting from the library and drops its search entry. `None` when the meeting is
    /// unknown or already deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn delete_meeting(&self, meeting: MeetingId) -> Result<Option<MeetingDeletion>> {
        let _ = meeting;
        todo!()
    }
}
