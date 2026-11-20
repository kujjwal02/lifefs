//! What the app knows of the huddle reader, from its notices. The reader thread reads it before
//! each poll, so a tray Stop stops sending the huddle's lines.

use lifefs_huddle_captions::HuddleId;

/// The reader as the app sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderView {
    /// Started; no notice yet.
    Starting,
    /// The app lacks the Accessibility permission, so nothing is read.
    PermissionMissing,
    /// The channel secret file cannot be read or written, so no reader runs. `path` is the file the
    /// user fixes or removes.
    KeyUnreadable {
        path: String,
    },
    /// No huddle window is open.
    NoHuddle,
    Recording {
        huddle_id: HuddleId,
    },
    /// The user stopped this huddle from the menu. Lines are read but not sent until it ends.
    Stopped {
        huddle_id: HuddleId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderEvent {
    KeyUnreadable {
        path: String,
    },
    PermissionMissing,
    PermissionGranted,
    /// No huddle showed in the first seconds after start.
    NoWindowYet,
    HuddleStarted {
        huddle_id: HuddleId,
    },
    HuddleEnded {
        huddle_id: HuddleId,
    },
    /// The tray's Stop, for the call whose session id is the huddle id.
    StopRequested {
        session_id: String,
    },
}

impl ReaderView {
    /// The next view. An event about another huddle, or one that does not apply, keeps the view.
    #[must_use]
    pub fn step(self, event: ReaderEvent) -> Self {
        match (self, event) {
            (_, ReaderEvent::KeyUnreadable { path }) => Self::KeyUnreadable { path },
            (_, ReaderEvent::PermissionMissing) => Self::PermissionMissing,
            (Self::PermissionMissing | Self::Starting, ReaderEvent::PermissionGranted)
            | (Self::Starting, ReaderEvent::NoWindowYet) => Self::NoHuddle,
            (Self::Stopped { huddle_id }, ReaderEvent::HuddleStarted { huddle_id: started })
                if huddle_id == started =>
            {
                Self::Stopped { huddle_id }
            }
            (_, ReaderEvent::HuddleStarted { huddle_id }) => Self::Recording { huddle_id },
            (
                Self::Recording { huddle_id } | Self::Stopped { huddle_id },
                ReaderEvent::HuddleEnded { huddle_id: ended },
            ) if huddle_id == ended => Self::NoHuddle,
            (Self::Recording { huddle_id }, ReaderEvent::StopRequested { session_id })
                if huddle_id.as_str() == session_id =>
            {
                Self::Stopped { huddle_id }
            }
            (
                view @ (Self::Starting
                | Self::PermissionMissing
                | Self::KeyUnreadable { .. }
                | Self::NoHuddle
                | Self::Recording { .. }
                | Self::Stopped { .. }),
                ReaderEvent::PermissionGranted
                | ReaderEvent::NoWindowYet
                | ReaderEvent::HuddleEnded { .. }
                | ReaderEvent::StopRequested { .. },
            ) => view,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::PermissionMissing => "permission_missing",
            Self::KeyUnreadable { .. } => "key_unreadable",
            Self::NoHuddle => "no_huddle",
            Self::Recording { .. } => "recording",
            Self::Stopped { .. } => "stopped",
        }
    }

    #[must_use]
    pub const fn is_recording_stopped(&self) -> bool {
        matches!(self, Self::Stopped { .. })
    }
}
