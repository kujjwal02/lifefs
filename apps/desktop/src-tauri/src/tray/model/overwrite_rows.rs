//! Overwrite my edits in a meeting's submenu, and where the owner's last press of it stands, so
//! the press shows at once and its failure stays in view (decision 141).

use super::{Feed, MenuEntry, NoteRow, TrayAction, TrayState, action, text};
use crate::main_view_ids::MeetingId;
use crate::server::NoteProgress;

/// Where the owner's last Overwrite my edits of one note stands. No entry: no press, or its note
/// was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOverwrite {
    /// The reprocess is on its way or running.
    Sent,
    /// The request left and no answer came. The server may still write the note, so the row
    /// keeps "Overwriting…" until the poll shows it, and the action stays in case it never does.
    Unconfirmed,
    /// The server answered 409 and named why.
    Refused(OverwriteRefusal),
    /// The server could not be reached or did not write the note.
    Failed,
}

/// Why the server refused an overwrite, in the causes the owner acts on differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverwriteRefusal {
    /// A job or another reprocess of the meeting runs; a later press can go through.
    Busy,
    /// The note's input or newest render changed after the menu offered the row.
    NoteChanged,
    NoTranscript,
    NoNotesFolder,
    /// The render stopped on a fault only the owner fixes. The server's sentence names it.
    NeedsYou,
}

impl TrayState {
    /// Records the owner's press, or how the server answered it.
    pub fn show_edit_overwrite(&mut self, meeting_id: MeetingId, overwrite: EditOverwrite) {
        self.edit_overwrites
            .retain(|(shown, _)| *shown != meeting_id);
        self.edit_overwrites.push((meeting_id, overwrite));
    }

    /// Shows the poll's notes. A press stays only while its note still reads "Not updated: you
    /// edited it": any other state is the new render, or a note the edits no longer hold back.
    /// A failed read keeps every press, since it says nothing of the notes.
    pub fn show_notes(&mut self, notes: Feed<Vec<NoteRow>>) {
        if let Feed::Read(rows) = &notes {
            self.edit_overwrites.retain(|(meeting_id, _)| {
                rows.iter().any(|row| {
                    row.meeting_id == *meeting_id && row.progress == NoteProgress::EditsBlockNote
                })
            });
        }
        self.notes = notes;
    }

    pub(super) fn edit_overwrite(&self, meeting_id: &MeetingId) -> Option<EditOverwrite> {
        self.edit_overwrites
            .iter()
            .find(|(shown, _)| shown == meeting_id)
            .map(|(_, overwrite)| *overwrite)
    }
}

/// The note state the submenu title shows: a sent overwrite writes the note.
pub(super) const fn shown_progress(
    progress: NoteProgress,
    overwrite: Option<EditOverwrite>,
) -> NoteProgress {
    match (progress, overwrite) {
        (NoteProgress::EditsBlockNote, Some(EditOverwrite::Sent | EditOverwrite::Unconfirmed)) => {
            NoteProgress::Writing
        }
        (
            NoteProgress::Ready
            | NoteProgress::Writing
            | NoteProgress::TooShort
            | NoteProgress::SummaryFailed
            | NoteProgress::NoteFailed
            | NoteProgress::Cancelled
            | NoteProgress::EditsBlockNote,
            _,
        ) => progress,
    }
}

/// The overwrite rows of a meeting's submenu, only for a note the owner's edits held back. A
/// sent overwrite replaces the action with a disabled row, so a second press cannot send a
/// second reprocess. A refused or failed one keeps the action, so the owner can press again.
pub(super) fn overwrite_entries(row: &NoteRow, overwrite: Option<EditOverwrite>) -> Vec<MenuEntry> {
    if row.progress != NoteProgress::EditsBlockNote {
        return Vec::new();
    }
    let overwrite_action = || {
        action(
            text::OVERWRITE_EDITS,
            TrayAction::OverwriteEdits {
                meeting_id: row.meeting_id.clone(),
                meeting_title: row.title.clone(),
            },
            None,
        )
    };
    match overwrite {
        None => vec![overwrite_action()],
        Some(EditOverwrite::Sent) => vec![MenuEntry::Status(text::OVERWRITING.to_owned())],
        Some(EditOverwrite::Unconfirmed) => vec![
            MenuEntry::Status(text::OVERWRITING.to_owned()),
            overwrite_action(),
        ],
        Some(EditOverwrite::Refused(refusal)) => vec![
            MenuEntry::Status(text::overwrite_refused(refusal).to_owned()),
            overwrite_action(),
        ],
        Some(EditOverwrite::Failed) => vec![
            MenuEntry::Status(text::OVERWRITE_FAILED.to_owned()),
            overwrite_action(),
        ],
    }
}
