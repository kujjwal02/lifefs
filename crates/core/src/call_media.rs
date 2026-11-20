//! The lifecycle of one call's media files on the Mac, and the manifest that names the files.
//! [`step`] is the only way a [`CallMedia`] state changes. A call's media is deleted only in
//! [`CallMedia::Purged`], which follows a verified archive.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

pub use crate::media_manifest::{
    MediaFile, MediaManifest, MediaPath, MediaPathError, MediaRole, Sha256Hex, Sha256HexError,
    VideoPresence,
};
use crate::{ClosedSet, UnknownVariant};

/// Where a call's media files are in their life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallMedia {
    /// The raw stems and video segments are in the call folder.
    Stems,
    /// The finalize job runs.
    Finalizing,
    /// The mixed audio, the video and the manifest are written.
    Finalized,
    /// Drive holds a copy that passed the size and checksum check.
    Archived,
    /// The local files are deleted. Drive holds the only copy.
    Purged,
    /// The finalize job failed. The stems are intact.
    FinalizeFailed,
}

impl ClosedSet for CallMedia {
    const FIELD: &'static str = "call_media";
}

/// What happened to a call's media.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CallMediaEvent {
    FinalizeStarted,
    FinalizeSucceeded,
    FinalizeFailed,
    /// Drive returned the size and checksum of every finalized file, and each matched.
    ArchiveVerified,
    /// The files came back from Drive to the call folder.
    Restored,
    /// The retention period after the call is over.
    PurgeDue,
}

impl ClosedSet for CallMediaEvent {
    const FIELD: &'static str = "call_media_event";
}

/// An event the current state does not accept. Names the state, the event and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("call media in state {current} does not accept event {event}: {reason}")]
pub struct CallMediaError {
    pub current: CallMedia,
    pub event: CallMediaEvent,
    pub reason: CallMediaRejection,
}

/// Why [`step`] refused an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallMediaRejection {
    #[error("the transition table has no such move")]
    NotInTable,
    /// Decision 64: the mixed audio, the video and the manifest are written, so a finalize does
    /// not run again.
    #[error("the call's media is finalized already")]
    AlreadyFinalized,
    #[error("no finalize runs")]
    NotFinalizing,
    #[error("the call's media is not finalized yet")]
    NotFinalized,
    #[error("Drive holds no verified copy")]
    NotArchived,
    #[error("Drive holds a verified copy already")]
    AlreadyArchived,
    #[error("the local files are purged already")]
    AlreadyPurged,
}

/// One legal move: in state `from`, event `event` leads to state `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CallMediaTransitionRule {
    from: CallMedia,
    event: CallMediaEvent,
    to: CallMedia,
}

const fn rule(from: CallMedia, event: CallMediaEvent, to: CallMedia) -> CallMediaTransitionRule {
    CallMediaTransitionRule { from, event, to }
}

/// Every legal move. [`step`] rejects a move missing from this table. `Purged` is a target only from `Archived`, so no path deletes media
/// that Drive has not verified.
const CALL_MEDIA_TRANSITIONS: &[CallMediaTransitionRule] = {
    use CallMedia as S;
    use CallMediaEvent as E;
    &[
        rule(S::Stems, E::FinalizeStarted, S::Finalizing),
        // Decision 64: a host killed during the mux leaves a stored `Finalizing`, and the resumed
        // job starts the finalize again.
        rule(S::Finalizing, E::FinalizeStarted, S::Finalizing),
        rule(S::Finalizing, E::FinalizeSucceeded, S::Finalized),
        rule(S::Finalizing, E::FinalizeFailed, S::FinalizeFailed),
        // A failed finalize job can be queued again.
        rule(S::FinalizeFailed, E::FinalizeStarted, S::Finalizing),
        rule(S::Finalized, E::ArchiveVerified, S::Archived),
        rule(S::Archived, E::Restored, S::Archived),
        rule(S::Archived, E::PurgeDue, S::Purged),
        // A restore after a purge puts the files back on disk next to the Drive copy.
        rule(S::Purged, E::Restored, S::Archived),
    ]
};

/// # Errors
/// Returns [`CallMediaError`] when `current` does not accept `event`, with the reason.
pub fn step(current: &CallMedia, event: &CallMediaEvent) -> Result<CallMedia, CallMediaError> {
    let refuse = |reason| CallMediaError {
        current: *current,
        event: *event,
        reason,
    };
    let next = propose(*current, *event).map_err(refuse)?;
    let is_legal = CALL_MEDIA_TRANSITIONS
        .iter()
        .any(|candidate| *candidate == rule(*current, *event, next));
    if !is_legal {
        return Err(refuse(CallMediaRejection::NotInTable));
    }
    Ok(next)
}

fn propose(current: CallMedia, event: CallMediaEvent) -> Result<CallMedia, CallMediaRejection> {
    use CallMedia as S;
    use CallMediaEvent as E;
    use CallMediaRejection as R;
    match event {
        E::FinalizeStarted => match current {
            S::Stems | S::Finalizing | S::FinalizeFailed => Ok(S::Finalizing),
            S::Finalized | S::Archived | S::Purged => Err(R::AlreadyFinalized),
        },
        E::FinalizeSucceeded => finalize_ended(current, S::Finalized),
        E::FinalizeFailed => finalize_ended(current, S::FinalizeFailed),
        E::ArchiveVerified => match current {
            S::Finalized => Ok(S::Archived),
            S::Stems | S::Finalizing | S::FinalizeFailed => Err(R::NotFinalized),
            S::Archived | S::Purged => Err(R::AlreadyArchived),
        },
        E::Restored => match current {
            S::Archived | S::Purged => Ok(S::Archived),
            S::Stems | S::Finalizing | S::Finalized | S::FinalizeFailed => Err(R::NotArchived),
        },
        E::PurgeDue => match current {
            S::Archived => Ok(S::Purged),
            S::Purged => Err(R::AlreadyPurged),
            S::Stems | S::Finalizing | S::Finalized | S::FinalizeFailed => Err(R::NotArchived),
        },
    }
}

/// A running finalize ended in `outcome`.
fn finalize_ended(current: CallMedia, outcome: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalizing => Ok(outcome),
        CallMedia::Stems | CallMedia::FinalizeFailed => Err(CallMediaRejection::NotFinalizing),
        CallMedia::Finalized | CallMedia::Archived | CallMedia::Purged => {
            Err(CallMediaRejection::AlreadyFinalized)
        }
    }
}

/// The end of a capture's last sample: the `at` of every media line of that capture. The store
/// finds a capture's media record by the call key and this time, and the line's external id
/// carries it, so a media line written twice gets one id. A line timed by its writing would tie
/// an archive or a purge of a recurring meeting to the wrong call. Build it only where the
/// capture's samples are counted, or take it from the media record the server sent.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct CaptureEnd(Timestamp);

impl CaptureEnd {
    /// `ended_at` is the wall time just after the capture's last sample.
    #[must_use]
    pub const fn of_last_sample(ended_at: Timestamp) -> Self {
        Self(ended_at)
    }

    #[must_use]
    pub const fn timestamp(self) -> Timestamp {
        self.0
    }
}

/// Why the desktop kept the local files of a record the server marked due for purge
/// (decision 79). The meeting page shows it as "Kept on this Mac: <reason>".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum PurgeKept {
    /// The call ended less than the retention period ago by the Mac's clock.
    TooRecent,
    /// The record names no Drive folder, so no archive can be checked.
    NoArchiveFolder,
    /// A manifest path names the same file twice.
    DuplicatePath,
    /// The manifest lists no media file.
    NoMedia,
    /// No call folder of the call key holds the manifest's files, or more than one does.
    NoMatchingFolder,
    /// Drive does not hold every manifest file in the record's folder now.
    ArchiveNotVerified,
    /// The call folder's desktop job is not done.
    JobOpen,
    /// A file could not be deleted.
    DeleteFailed,
}

impl ClosedSet for PurgeKept {
    const FIELD: &'static str = "purge_kept";
}
