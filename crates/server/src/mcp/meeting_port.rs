//! What the meeting tools and Ask need from the meeting library, and nothing more.
//! [`crate::postgres_meetings`] implements it over `lifefs_store::library`.

use jiff::Timestamp;
use serde::Serialize;
use uuid::Uuid;

/// Why a library call failed. No store message reaches a client or a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MeetingPortError {
    #[error("no such meeting")]
    NotFound,
    /// The note changed since the caller read it, or `old_text` is not in it exactly once.
    #[error("the note is not in the state the edit expects")]
    Conflict,
    #[error("the database cannot be reached")]
    Unreachable,
    #[error("the store failed")]
    Internal,
}

impl MeetingPortError {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(self) -> &'static str {
        match self {
            Self::NotFound => "meeting_not_found",
            Self::Conflict => "note_conflict",
            Self::Unreachable => "store_unreachable",
            Self::Internal => "store_internal",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingSummary {
    pub id: Uuid,
    pub title: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MeetingDetail {
    pub id: Uuid,
    pub title: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub attendees: Vec<String>,
    /// The `CallMedia` state name, when the call has media.
    pub media_state: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscriptLine {
    pub seq: i64,
    pub speaker: String,
    pub start_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NoteView {
    pub markdown: String,
    pub revision: i64,
}

#[derive(Debug, Clone)]
pub struct NoteEdit {
    pub expected_revision: i64,
    pub old_text: String,
    pub new_text: String,
}

/// Lines per transcript page and meetings per list page.
pub const PAGE_SIZE: u32 = 100;

#[async_trait::async_trait]
pub trait MeetingPort: Send + Sync + 'static {
    async fn search_meetings(
        &self,
        text: &str,
        limit: u32,
    ) -> Result<Vec<MeetingSummary>, MeetingPortError>;

    /// Newest first, [`PAGE_SIZE`] meetings per page, pages from 0.
    async fn list_meetings(&self, page: u32) -> Result<Vec<MeetingSummary>, MeetingPortError>;

    async fn meeting(&self, id: Uuid) -> Result<MeetingDetail, MeetingPortError>;

    /// In seq order, [`PAGE_SIZE`] lines per page, pages from 0.
    async fn transcript(
        &self,
        id: Uuid,
        page: u32,
    ) -> Result<Vec<TranscriptLine>, MeetingPortError>;

    async fn note(&self, id: Uuid) -> Result<NoteView, MeetingPortError>;

    async fn edit_note(&self, id: Uuid, edit: &NoteEdit) -> Result<NoteView, MeetingPortError>;

    /// Whether the meeting's transcript has a line with this seq. A missing meeting is `false`.
    async fn has_transcript_line(&self, id: Uuid, seq: i64) -> Result<bool, MeetingPortError>;
}
