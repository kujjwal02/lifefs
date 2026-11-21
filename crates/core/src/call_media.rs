//! The lifecycle of one call's media files on the Mac, and the manifest that names the files.
//! [`step`] is the only way a [`CallMedia`] state changes. The retention purge deletes the local
//! files only from [`CallMedia::PurgeDue`] or [`CallMedia::PurgeKept`], which follow a verified
//! archive. The erase of a purged meeting's media (decision 93) runs from
//! [`CallMedia::EraseDue`] and removes every copy.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

pub use crate::media_manifest::{
    MediaFile, MediaManifest, MediaPath, MediaPathError, MediaRole, Sha256Hex, Sha256HexError,
    VideoPresence, stem_segment_of,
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
    /// The retention is over (decision 84). Drive is the copy of record, and the desktop may
    /// delete the local files.
    PurgeDue,
    /// Due for purge, and the desktop's last purge pass kept the local files for a reason
    /// (decision 79). The next pass tries again.
    PurgeKept,
    /// The desktop deleted the local files. Drive holds the only copy.
    Purged,
    /// The finalize job failed. The stems are intact.
    FinalizeFailed,
    /// The call's meeting was purged (decision 93). Every copy goes: the files on the Mac and
    /// the Drive folder.
    EraseDue,
    /// The desktop reported every copy gone.
    Erased,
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
    /// The desktop kept the local files of a record due for purge.
    PurgeKept,
    /// The desktop deleted the local files of a record due for purge.
    LocalFilesDeleted,
    /// The call's meeting was purged, so every copy of its media is to go.
    EraseRequested,
    /// The desktop erased the local files and the Drive folder.
    Erased,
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
    #[error("the call's media is due for purge already")]
    AlreadyDue,
    #[error("the call's media is not due for purge")]
    NotDue,
    #[error("the local files are purged already")]
    AlreadyPurged,
    /// Decision 93: once the meeting is purged, no line brings the media back or moves it on.
    #[error("the call's media is being erased")]
    Erasing,
    #[error("the call's media is erased already")]
    AlreadyErased,
    #[error("no erase of the call's media was asked for")]
    EraseNotRequested,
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

/// Every legal move. [`step`] rejects a move missing from this table. `Purged` is a target only
/// from `PurgeDue` and `PurgeKept`, which only `Archived` reaches, so no path deletes media that
/// Drive has not verified. `EraseDue` and `Erased` take no event but the erase's own, so nothing
/// brings back the media of a purged meeting.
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
        rule(S::Archived, E::PurgeDue, S::PurgeDue),
        rule(S::PurgeDue, E::PurgeKept, S::PurgeKept),
        // A later pass keeps the files for another reason.
        rule(S::PurgeKept, E::PurgeKept, S::PurgeKept),
        rule(S::PurgeDue, E::LocalFilesDeleted, S::Purged),
        rule(S::PurgeKept, E::LocalFilesDeleted, S::Purged),
        // A restore puts the files back on disk next to the Drive copy, and the retention
        // counts again.
        rule(S::PurgeDue, E::Restored, S::Archived),
        rule(S::PurgeKept, E::Restored, S::Archived),
        rule(S::Purged, E::Restored, S::Archived),
        // The server stores no `Stems` or `Finalizing` record today; these rules keep an erase
        // possible for any record that is not yet archived, should one be stored.
        rule(S::Stems, E::EraseRequested, S::EraseDue),
        rule(S::Finalizing, E::EraseRequested, S::EraseDue),
        rule(S::Finalized, E::EraseRequested, S::EraseDue),
        rule(S::FinalizeFailed, E::EraseRequested, S::EraseDue),
        rule(S::Archived, E::EraseRequested, S::EraseDue),
        rule(S::PurgeDue, E::EraseRequested, S::EraseDue),
        rule(S::PurgeKept, E::EraseRequested, S::EraseDue),
        rule(S::Purged, E::EraseRequested, S::EraseDue),
        rule(S::EraseDue, E::Erased, S::Erased),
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
    match event {
        E::FinalizeStarted => finalize_started(current),
        E::FinalizeSucceeded => finalize_ended(current, S::Finalized),
        E::FinalizeFailed => finalize_ended(current, S::FinalizeFailed),
        E::ArchiveVerified => archive_verified(current),
        E::Restored => restored(current),
        E::PurgeDue => purge_due(current),
        E::PurgeKept => purge_reported(current, S::PurgeKept),
        E::LocalFilesDeleted => purge_reported(current, S::Purged),
        E::EraseRequested => erase_requested(current),
        E::Erased => erased(current),
    }
}

/// Every state but the erase's own takes the request: a purged meeting's media goes whatever
/// its life had reached.
const fn erase_requested(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged => Ok(CallMedia::EraseDue),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn erased(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::EraseDue => Ok(CallMedia::Erased),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged => Err(CallMediaRejection::EraseNotRequested),
    }
}

const fn finalize_started(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Stems | CallMedia::Finalizing | CallMedia::FinalizeFailed => {
            Ok(CallMedia::Finalizing)
        }
        CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged => Err(CallMediaRejection::AlreadyFinalized),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// A running finalize ended in `outcome`.
const fn finalize_ended(
    current: CallMedia,
    outcome: CallMedia,
) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalizing => Ok(outcome),
        CallMedia::Stems | CallMedia::FinalizeFailed => Err(CallMediaRejection::NotFinalizing),
        CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::Purged => Err(CallMediaRejection::AlreadyFinalized),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn archive_verified(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Finalized => Ok(CallMedia::Archived),
        CallMedia::Stems | CallMedia::Finalizing | CallMedia::FinalizeFailed => {
            Err(CallMediaRejection::NotFinalized)
        }
        CallMedia::Archived | CallMedia::PurgeDue | CallMedia::PurgeKept | CallMedia::Purged => {
            Err(CallMediaRejection::AlreadyArchived)
        }
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn restored(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Archived | CallMedia::PurgeDue | CallMedia::PurgeKept | CallMedia::Purged => {
            Ok(CallMedia::Archived)
        }
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed => Err(CallMediaRejection::NotArchived),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

const fn purge_due(current: CallMedia) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::Archived => Ok(CallMedia::PurgeDue),
        CallMedia::PurgeDue | CallMedia::PurgeKept => Err(CallMediaRejection::AlreadyDue),
        CallMedia::Purged => Err(CallMediaRejection::AlreadyPurged),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed => Err(CallMediaRejection::NotArchived),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
    }
}

/// The desktop's report on a record due for purge: it kept the files, or deleted them.
const fn purge_reported(
    current: CallMedia,
    outcome: CallMedia,
) -> Result<CallMedia, CallMediaRejection> {
    match current {
        CallMedia::PurgeDue | CallMedia::PurgeKept => Ok(outcome),
        CallMedia::Purged => Err(CallMediaRejection::AlreadyPurged),
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::FinalizeFailed
        | CallMedia::Archived => Err(CallMediaRejection::NotDue),
        CallMedia::EraseDue => Err(CallMediaRejection::Erasing),
        CallMedia::Erased => Err(CallMediaRejection::AlreadyErased),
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
    /// The archive setting is off, so the Drive copy cannot be checked.
    ArchiveOff,
    /// The Google sign-in gives no Drive access, so the Drive copy cannot be checked.
    DriveNeedsConsent,
    /// The receipt in the call folder names another Drive folder than the record.
    OtherDriveFolder,
    /// This Mac could not read the folder's receipt, its job row or the job queue.
    LocalFault,
}

impl ClosedSet for PurgeKept {
    const FIELD: &'static str = "purge_kept";
}
