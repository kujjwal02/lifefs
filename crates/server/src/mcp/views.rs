//! The JSON the meeting tools return, made from the library's store types. Ids are UUIDs and
//! numbers are JSON integers, so an agent reads one shape across tools.

use jiff::Timestamp;
use lifefs_store::{MeetingMedia, NoteRevision, TranscriptLine as StoredLine};
use serde::Serialize;
use uuid::Uuid;

/// Lines per transcript page and meetings per list page.
pub(super) const PAGE_SIZE: u32 = 100;

#[derive(Debug, Clone, Serialize)]
pub(super) struct MeetingSummary {
    pub id: Uuid,
    pub title: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub attendees: Vec<String>,
    /// The `CallMedia` state name, when the call has media. `imported_on_mac` or
    /// `imported_on_drive` for a meeting imported from meeting-capture with a recording.
    pub media_state: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct TranscriptLine {
    pub seq: i64,
    pub speaker: String,
    pub start_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct NoteView {
    pub markdown: String,
    pub revision: i64,
}

pub(super) fn page_offset(page: u32) -> u32 {
    page.saturating_mul(PAGE_SIZE)
}

pub(super) fn summary(meeting: lifefs_store::MeetingSummary) -> MeetingSummary {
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

pub(super) fn detail(detail: lifefs_store::MeetingDetail) -> MeetingDetail {
    let media_state = match detail.media {
        MeetingMedia::Untracked => None,
        MeetingMedia::Tracked(state) => Some(state.to_string()),
        MeetingMedia::Imported(imported) => Some(imported.as_str().to_owned()),
    };
    MeetingDetail {
        summary: summary(detail.summary),
        attendees: detail.attendee_names,
        media_state,
    }
}

pub(super) fn line(line: StoredLine) -> TranscriptLine {
    TranscriptLine {
        seq: i64::from(line.seq),
        speaker: line.speaker,
        start_ms: i64::try_from(line.start_ms).unwrap_or(i64::MAX),
        text: line.text,
    }
}

pub(super) fn note(revision: NoteRevision) -> NoteView {
    NoteView {
        markdown: revision.markdown,
        revision: i64::from(revision.revision),
    }
}
