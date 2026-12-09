//! `GET /calls/recent` mapped to the tray's note rows and to each call's meeting.

use super::{CallMeeting, NoteProgress, RecentNote};
use crate::server_replies::{self, RecentCallView};

/// Calls asked for so that open calls and calls with no note yet leave enough rows.
pub(super) const RECENT_CALL_WINDOW: u8 = 20;

/// `None` for an open call, or a call the server has no meeting for yet.
pub(super) fn note_of(call: RecentCallView) -> Option<RecentNote> {
    let note = match call.note {
        server_replies::NoteState::CallOpen => return None,
        server_replies::NoteState::WritingNote => NoteProgress::Writing,
        server_replies::NoteState::TooShort => NoteProgress::TooShort,
        server_replies::NoteState::NoteReady => NoteProgress::Ready,
        server_replies::NoteState::SummaryFailed => NoteProgress::SummaryFailed,
        server_replies::NoteState::NoteFailed => NoteProgress::NoteFailed,
        server_replies::NoteState::Cancelled => NoteProgress::Cancelled,
        server_replies::NoteState::EditsBlockNote => NoteProgress::EditsBlockNote,
    };
    Some(RecentNote {
        meeting_id: call.meeting_id?,
        title: call
            .call
            .title
            .unwrap_or_else(|| "Untitled call".to_owned()),
        note,
    })
}

/// `None` for a call the server has no meeting for yet.
pub(super) fn meeting_of(call: &RecentCallView) -> Option<CallMeeting> {
    Some(CallMeeting {
        call_id: call.call.id.clone(),
        meeting_id: call.meeting_id.clone()?,
    })
}
