//! The lifecycle of a meeting's delete (decision 65), as one enum and a pure `step`. A delete
//! hides the meeting; an undo shows it again until the purge is due; the purge erases the
//! content, then the media.

use jiff::{SignedDuration, Timestamp};

use crate::{Error, Result};

/// How long a deleted meeting can be restored before its content is erased (decision 65).
const MEETING_UNDO_DAYS: i64 = 30;

/// Where a meeting is in its delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MeetingErasure {
    /// Not deleted: the library shows it.
    Shown,
    /// Deleted and hidden. The content stays until `purge_after`, so an undo restores it.
    Hidden { purge_after: Timestamp },
    /// The transcript, extraction, note, exports and observation content are erased. The media
    /// erase is asked for and has not finished.
    ContentErased,
    /// The content and the media are erased.
    Purged,
}

/// What happens to a meeting's delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MeetingErasureEvent {
    /// The owner deleted the meeting at `at`.
    Deleted { at: Timestamp },
    /// The owner undid the delete.
    Restored,
    /// The purge erased the content.
    ContentErased,
    /// The media module reported the call's media gone.
    MediaErased,
    /// The meeting came from no call, or its call has no media record.
    NoMedia,
    /// The desktop deleted the imported meeting's old call log (decision 96).
    OldCallLogErased,
}

impl MeetingErasureEvent {
    /// The `event` column value of a transition.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Deleted { .. } => "deleted",
            Self::Restored => "restored",
            Self::ContentErased => "content_erased",
            Self::MediaErased => "media_erased",
            Self::NoMedia => "no_media",
            Self::OldCallLogErased => "old_call_log_erased",
        }
    }
}

impl MeetingErasure {
    pub(super) const HIDDEN: &'static str = "hidden";
    pub(super) const CONTENT_ERASED: &'static str = "content_erased";

    /// The `state` column value. `Shown` has no row; the transitions table names it.
    #[must_use]
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::Hidden { .. } => Self::HIDDEN,
            Self::ContentErased => Self::CONTENT_ERASED,
            Self::Purged => "purged",
        }
    }

    pub(super) fn from_row(state: &str, purge_after: Timestamp) -> Result<Self> {
        match state {
            Self::HIDDEN => Ok(Self::Hidden { purge_after }),
            Self::CONTENT_ERASED => Ok(Self::ContentErased),
            "purged" => Ok(Self::Purged),
            _ => Err(Error::Corrupt {
                field: "meeting_deletions.state",
            }),
        }
    }
}

/// Why `step` refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ErasureRefusal {
    AlreadyDeleted,
    NotDeleted,
    /// The content is erased or being erased.
    UndoWindowOver,
    PurgeNotDue,
    ContentNotErased,
}

/// The next state, or why the event does not apply. `now` decides whether a purge is due.
///
/// # Errors
/// [`ErasureRefusal`] for an event the state does not take.
pub(super) fn step(
    current: MeetingErasure,
    event: MeetingErasureEvent,
    now: Timestamp,
) -> std::result::Result<MeetingErasure, ErasureRefusal> {
    use MeetingErasure as S;
    use MeetingErasureEvent as E;
    match (current, event) {
        (S::Shown, E::Deleted { at }) => Ok(S::Hidden {
            purge_after: at + SignedDuration::from_hours(24 * MEETING_UNDO_DAYS),
        }),
        (S::Hidden { .. } | S::ContentErased | S::Purged, E::Deleted { .. }) => {
            Err(ErasureRefusal::AlreadyDeleted)
        }
        // At `purge_after` the purge may already be deleting files, so the undo ends then, not
        // when the sweep gets to the meeting.
        (S::Hidden { purge_after }, E::Restored) => {
            if now < purge_after {
                Ok(S::Shown)
            } else {
                Err(ErasureRefusal::UndoWindowOver)
            }
        }
        (
            S::Shown,
            E::Restored | E::ContentErased | E::MediaErased | E::NoMedia | E::OldCallLogErased,
        ) => Err(ErasureRefusal::NotDeleted),
        (S::ContentErased | S::Purged, E::Restored | E::ContentErased) => {
            Err(ErasureRefusal::UndoWindowOver)
        }
        (S::Hidden { purge_after }, E::ContentErased) => {
            if now < purge_after {
                Err(ErasureRefusal::PurgeNotDue)
            } else {
                Ok(S::ContentErased)
            }
        }
        (S::Hidden { .. }, E::MediaErased | E::NoMedia | E::OldCallLogErased) => {
            Err(ErasureRefusal::ContentNotErased)
        }
        (S::ContentErased | S::Purged, E::MediaErased | E::NoMedia) => Ok(S::Purged),
        // The purge waits for the log before the media step, so a purged meeting has no log.
        (S::ContentErased, E::OldCallLogErased) => Ok(S::ContentErased),
        (S::Purged, E::OldCallLogErased) => Err(ErasureRefusal::UndoWindowOver),
    }
}
