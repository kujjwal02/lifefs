//! What the app knows of the huddle reader, from its notices. A menu Stop is not here: it lives
//! in the cursor, so a restart keeps it.

use lifefs_huddle_captions::HuddleId;

/// The reader as the app sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderView {
    /// Started; no notice yet.
    Starting,
    /// The app lacks the Accessibility permission, so nothing is read.
    PermissionMissing,
    /// The channel secret file cannot be read or written, so no reader runs. `path` is the file the
    /// user fixes or removes. Only a later load of the secret leaves it, since no reader runs to
    /// send any other notice.
    KeyUnreadable {
        path: String,
    },
    /// The outbox cannot be read, so the reader waits for its stored cursor and reads nothing.
    /// Only a later read of the cursor leaves it.
    CursorUnreadable,
    /// No huddle window is open.
    NoHuddle,
    Recording {
        huddle_id: HuddleId,
    },
    /// A huddle is open that started while `slack-huddle` was paused. Nothing of it is recorded.
    Declined {
        huddle_id: HuddleId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderEvent {
    KeyUnreadable {
        path: String,
    },
    /// The channel secret loaded after it could not, and the reader starts.
    KeyLoaded,
    CursorUnreadable,
    /// The cursor loaded after the outbox could not be read.
    CursorLoaded,
    PermissionMissing,
    PermissionGranted,
    /// No huddle showed in the first seconds after start.
    NoWindowYet,
    HuddleStarted {
        huddle_id: HuddleId,
    },
    HuddleDeclined {
        huddle_id: HuddleId,
    },
    HuddleEnded {
        huddle_id: HuddleId,
    },
}

impl ReaderView {
    /// The next view. An event about another huddle, or one that does not apply, keeps the view.
    #[must_use]
    pub fn step(self, event: ReaderEvent) -> Self {
        match (self, event) {
            (Self::KeyUnreadable { .. }, ReaderEvent::KeyLoaded)
            | (Self::CursorUnreadable, ReaderEvent::CursorLoaded) => Self::Starting,
            (_, ReaderEvent::CursorUnreadable)
            | (
                Self::CursorUnreadable,
                ReaderEvent::KeyLoaded
                | ReaderEvent::PermissionGranted
                | ReaderEvent::NoWindowYet
                | ReaderEvent::HuddleEnded { .. },
            ) => Self::CursorUnreadable,
            (
                view @ Self::KeyUnreadable { .. },
                ReaderEvent::KeyUnreadable { .. }
                | ReaderEvent::PermissionMissing
                | ReaderEvent::PermissionGranted
                | ReaderEvent::NoWindowYet
                | ReaderEvent::HuddleStarted { .. }
                | ReaderEvent::HuddleDeclined { .. }
                | ReaderEvent::HuddleEnded { .. }
                | ReaderEvent::CursorLoaded,
            ) => view,
            (_, ReaderEvent::KeyUnreadable { path }) => Self::KeyUnreadable { path },
            (_, ReaderEvent::PermissionMissing) => Self::PermissionMissing,
            (Self::PermissionMissing | Self::Starting, ReaderEvent::PermissionGranted)
            | (Self::Starting, ReaderEvent::NoWindowYet) => Self::NoHuddle,
            (_, ReaderEvent::HuddleStarted { huddle_id }) => Self::Recording { huddle_id },
            (_, ReaderEvent::HuddleDeclined { huddle_id }) => Self::Declined { huddle_id },
            (
                Self::Recording { huddle_id } | Self::Declined { huddle_id },
                ReaderEvent::HuddleEnded { huddle_id: ended },
            ) if huddle_id == ended => Self::NoHuddle,
            (
                view @ (Self::Starting
                | Self::PermissionMissing
                | Self::NoHuddle
                | Self::Recording { .. }
                | Self::Declined { .. }),
                ReaderEvent::KeyLoaded
                | ReaderEvent::PermissionGranted
                | ReaderEvent::NoWindowYet
                | ReaderEvent::HuddleEnded { .. }
                | ReaderEvent::CursorLoaded,
            ) => view,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::PermissionMissing => "permission_missing",
            Self::KeyUnreadable { .. } => "key_unreadable",
            Self::CursorUnreadable => "cursor_unreadable",
            Self::NoHuddle => "no_huddle",
            Self::Recording { .. } => "recording",
            Self::Declined { .. } => "declined",
        }
    }
}
