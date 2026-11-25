//! The meeting notes routes: the typed notes the summary step made and the owner's own notes.
//! Their own table keeps [`super::ApiRoute`]'s matches short.

use lifefs_core::TokenScope;

use super::LIBRARY_READER;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotesRoute {
    GetMeetingNotes,
    GetOwnerNotes,
    SaveOwnerNotes,
}

impl NotesRoute {
    pub(super) const fn method(self) -> &'static str {
        match self {
            Self::GetMeetingNotes | Self::GetOwnerNotes => "GET",
            Self::SaveOwnerNotes => "POST",
        }
    }

    pub(super) const fn template(self) -> &'static str {
        match self {
            Self::GetMeetingNotes => "/meetings/{meeting_id}/notes",
            Self::GetOwnerNotes | Self::SaveOwnerNotes => "/meetings/{meeting_id}/owner-notes",
        }
    }

    pub(super) const fn accepts(self) -> &'static [TokenScope] {
        match self {
            Self::GetMeetingNotes | Self::GetOwnerNotes => LIBRARY_READER,
            // The owner's own text: no agent writes it, and the table keeps no writer.
            Self::SaveOwnerNotes => &[TokenScope::MainWindow],
        }
    }
}
