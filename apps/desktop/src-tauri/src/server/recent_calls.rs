//! The tray summary's recent calls mapped to the tray's note rows and to each call's meeting. The
//! server lists 20 calls, so open calls and calls with no note yet leave enough note rows.

use super::{CallMeeting, NoteProgress, RecentCalls, RecentNote};
use crate::server_replies::{self, RecentCallView};

/// The last `note_limit` notes and every listed call's meeting, newest first.
pub(super) fn recent_of(calls: Vec<RecentCallView>, note_limit: u8) -> RecentCalls {
    let meetings = calls.iter().filter_map(meeting_of).collect();
    let notes = calls
        .into_iter()
        .filter_map(note_of)
        .take(usize::from(note_limit))
        .collect();
    RecentCalls { notes, meetings }
}

/// `None` for an open call, or a call the server has no meeting for yet.
fn note_of(call: RecentCallView) -> Option<RecentNote> {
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
fn meeting_of(call: &RecentCallView) -> Option<CallMeeting> {
    Some(CallMeeting {
        call_id: call.call.id.clone(),
        meeting_id: call.meeting_id.clone()?,
    })
}
