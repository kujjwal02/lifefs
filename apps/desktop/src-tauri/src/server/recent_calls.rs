//! The wire shape of `GET /calls/recent`, as far as the tray reads it, and its mapping to the
//! tray's note rows.

use jiff::Timestamp;
use serde::Deserialize;

use super::{NoteState, RecentNote};

/// Calls asked for so that open calls and calls with no note yet leave enough rows.
pub(super) const RECENT_CALL_WINDOW: u8 = 20;

/// One item of `GET /calls/recent`. The nested call holds more fields than the tray reads.
#[derive(Debug, Deserialize)]
pub(super) struct RecentCallReply {
    call: RecentCallInfo,
    meeting_id: Option<String>,
    note: NoteWord,
    note_path: Option<String>,
    failed_job_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RecentCallInfo {
    title: Option<String>,
    status: RecentCallStatus,
    updated_at: Timestamp,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum RecentCallStatus {
    Detected,
    Recording,
    Paused,
    Ended { ended_at: Timestamp },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NoteWord {
    CallOpen,
    WritingNote,
    NoteReady,
    TooShort,
    SummaryFailed,
    NoteFailed,
    Cancelled,
}

impl RecentCallReply {
    /// `None` for an open call, or a state whose file or job the server did not name.
    pub(super) fn into_note(self) -> Option<RecentNote> {
        let meeting_id = self.meeting_id?;
        let path = self.note_path;
        let job_id = self.failed_job_id.map(|job| job.to_string());
        let note = match self.note {
            NoteWord::CallOpen => return None,
            NoteWord::WritingNote => NoteState::Writing,
            NoteWord::TooShort => NoteState::TooShort,
            NoteWord::NoteReady => NoteState::Ready { path: path? },
            NoteWord::SummaryFailed => NoteState::SummaryFailed {
                path: path?,
                job_id: job_id?,
            },
            NoteWord::NoteFailed => NoteState::NoteFailed { job_id: job_id? },
            NoteWord::Cancelled => NoteState::Cancelled,
        };
        let ended_at = match self.call.status {
            RecentCallStatus::Ended { ended_at } => ended_at,
            RecentCallStatus::Detected | RecentCallStatus::Recording | RecentCallStatus::Paused => {
                self.call.updated_at
            }
        };
        Some(RecentNote {
            meeting_id,
            title: self
                .call
                .title
                .unwrap_or_else(|| "Untitled call".to_owned()),
            ended_at,
            note,
        })
    }
}
