//! The meeting library's reply shapes, and their mapping from the store's rows.

use jiff::Timestamp;
use lifefs_core::{CallId, CallMedia, MeetingId, SourceKind};
use lifefs_store::{
    ImportedMedia, MeetingMedia, MeetingSummary, MeetingTitleSource, TranscriptLine,
};
use serde::Serialize;
use utoipa::ToSchema;

use super::notes::NoteView;
use super::source_kind_schema;

/// Who gave the meeting its title.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TitleSourceView {
    Captured,
    Generated,
    User,
}

/// Where the call's media files are. `untracked`: the meeting has no media row.
/// `imported_on_mac` and `imported_on_drive`: a meeting imported from meeting-capture, whose
/// files `GET /meetings/{meeting_id}/imported-recording` lists.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaStateView {
    Untracked,
    ImportedOnMac,
    ImportedOnDrive,
    Stems,
    Finalizing,
    Finalized,
    Archived,
    PurgeDue,
    PurgeKept,
    Purged,
    VideoPurgeDue,
    VideoPurgeKept,
    VideoPurged,
    FinalizeFailed,
    EraseDue,
    Erased,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MeetingSummaryView {
    #[schema(value_type = String, format = Uuid)]
    pub meeting_id: MeetingId,
    #[schema(schema_with = source_kind_schema)]
    pub source: SourceKind,
    /// Absent for an untitled meeting.
    pub title: Option<String>,
    pub title_source: TitleSourceView,
    pub started_at: Timestamp,
    /// Absent until a transcript exists.
    pub duration_ms: Option<u64>,
    pub line_count: Option<u32>,
    /// The newest stored note revision, absent when the note has none.
    pub note_revision: Option<u32>,
    /// Start plus duration. Absent until a transcript exists.
    pub ended_at: Option<Timestamp>,
    pub attendees: Vec<String>,
    pub media: MediaStateView,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MeetingListView {
    pub meetings: Vec<MeetingSummaryView>,
    /// Meetings that match, over every page.
    pub total_count: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MeetingDetailView {
    pub meeting: MeetingSummaryView,
    /// Start plus duration. Absent until a transcript exists.
    pub ended_at: Option<Timestamp>,
    pub attendees: Vec<String>,
    /// Absent when the meeting has no note yet.
    pub note: Option<NoteView>,
    pub media: MediaStateView,
    /// The call a captured meeting came from. Absent for an imported meeting.
    #[schema(value_type = Option<String>, format = Uuid)]
    pub call_id: Option<CallId>,
    /// The name of the call's folder on the Mac. Absent until the finalize job reports it, and
    /// for an imported meeting with no recording.
    pub call_folder: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TranscriptLineView {
    /// The line's index in the transcript, from 0. Citations name it.
    pub seq: u32,
    pub speaker: String,
    /// The call's speaker separation number of a remote speech line. Null for a caption line, a
    /// mic line, and a remote line no speaker turn covers.
    pub speaker_number: Option<u8>,
    /// From the start of the call.
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TranscriptPageView {
    pub lines: Vec<TranscriptLineView>,
    pub offset: u32,
    /// Lines in the whole transcript.
    pub total_lines: u32,
}

pub(super) fn summary_view(summary: MeetingSummary) -> MeetingSummaryView {
    let ended_at = summary.duration_ms.and_then(|duration_ms| {
        let duration = jiff::SignedDuration::from_millis(i64::try_from(duration_ms).ok()?);
        summary.started_at.checked_add(duration).ok()
    });
    MeetingSummaryView {
        meeting_id: summary.id,
        source: summary.source_kind,
        title: summary.title,
        title_source: match summary.title_source {
            MeetingTitleSource::Captured => TitleSourceView::Captured,
            MeetingTitleSource::Generated => TitleSourceView::Generated,
            MeetingTitleSource::User => TitleSourceView::User,
        },
        started_at: summary.started_at,
        duration_ms: summary.duration_ms,
        line_count: summary.segment_count,
        note_revision: summary.note_revision,
        ended_at,
        attendees: summary.attendee_names,
        media: media_view(summary.media),
    }
}

const fn media_view(media: MeetingMedia) -> MediaStateView {
    match media {
        MeetingMedia::Untracked => MediaStateView::Untracked,
        MeetingMedia::Imported(ImportedMedia::OnMac) => MediaStateView::ImportedOnMac,
        MeetingMedia::Imported(ImportedMedia::OnDrive) => MediaStateView::ImportedOnDrive,
        MeetingMedia::Tracked(CallMedia::Stems) => MediaStateView::Stems,
        MeetingMedia::Tracked(CallMedia::Finalizing) => MediaStateView::Finalizing,
        // A withdrawn video purge leaves the video on the Mac as in `Finalized`; only a late
        // delete report can still move it.
        MeetingMedia::Tracked(CallMedia::Finalized | CallMedia::VideoPurgeWithdrawn) => {
            MediaStateView::Finalized
        }
        MeetingMedia::Tracked(CallMedia::Archived) => MediaStateView::Archived,
        MeetingMedia::Tracked(CallMedia::PurgeDue) => MediaStateView::PurgeDue,
        MeetingMedia::Tracked(CallMedia::PurgeKept) => MediaStateView::PurgeKept,
        MeetingMedia::Tracked(CallMedia::Purged) => MediaStateView::Purged,
        MeetingMedia::Tracked(CallMedia::VideoPurgeDue) => MediaStateView::VideoPurgeDue,
        MeetingMedia::Tracked(CallMedia::VideoPurgeKept) => MediaStateView::VideoPurgeKept,
        MeetingMedia::Tracked(CallMedia::VideoPurged) => MediaStateView::VideoPurged,
        MeetingMedia::Tracked(CallMedia::FinalizeFailed) => MediaStateView::FinalizeFailed,
        MeetingMedia::Tracked(CallMedia::EraseDue) => MediaStateView::EraseDue,
        MeetingMedia::Tracked(CallMedia::Erased) => MediaStateView::Erased,
    }
}

pub(super) fn line_view(line: TranscriptLine) -> TranscriptLineView {
    TranscriptLineView {
        seq: line.seq,
        speaker: line.speaker,
        speaker_number: line.speaker_number,
        start_ms: line.start_ms,
        end_ms: line.end_ms,
        text: line.text,
    }
}
