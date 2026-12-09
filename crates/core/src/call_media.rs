//! The lifecycle of one call's media files on the Mac, and the manifest that names the files.
//! [`step`] is the only way a [`CallMedia`] state changes. The retention purge deletes the local
//! files only from [`CallMedia::PurgeDue`] or [`CallMedia::PurgeKept`], which follow a verified
//! archive. The video purge of decision 112 deletes the video alone, with no Drive copy, from
//! [`CallMedia::VideoPurgeDue`] or [`CallMedia::VideoPurgeKept`]. The erase of a purged
//! meeting's media (decision 93) runs from [`CallMedia::EraseDue`] and removes every copy.

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

pub use crate::media_manifest::{
    MediaFile, MediaManifest, MediaPath, MediaPathError, MediaRole, Sha256Hex, Sha256HexError,
    VideoPresence, stem_segment_of,
};
use crate::{ClosedSet, UnknownVariant};

mod fragments;
mod transitions;

pub use fragments::{FragmentsKept, FragmentsReport};
pub use transitions::step;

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
    /// The retention is over and Drive holds no copy; the owner's switch lets the desktop
    /// delete the video (decision 112). The stems stay.
    VideoPurgeDue,
    /// Due for a video purge, and the last pass kept `call.mp4` for a reason (decision 79).
    VideoPurgeKept,
    /// The desktop deleted the video. The stems and the finalize record stay.
    VideoPurged,
    /// The owner's switch went off while a video purge was due. The files are on the Mac as in
    /// `Finalized`, but a desktop pass that held the mark may still report its delete, so the
    /// record takes that late delete. A new mark, a Drive copy or an erase moves it on.
    VideoPurgeWithdrawn,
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
    /// The retention period after the call is over, Drive holds no copy, and the owner's
    /// switch of decision 112 is on.
    VideoPurgeDue,
    /// The switch of decision 112 went off before the video was deleted.
    VideoPurgeWithdrawn,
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
    /// Decision 112: the video was deleted with no Drive copy, so the manifest's video cannot
    /// reach Drive.
    #[error("the video was deleted with no Drive copy")]
    VideoGone,
    /// Decision 93: once the meeting is purged, no line brings the media back or moves it on.
    #[error("the call's media is being erased")]
    Erasing,
    #[error("the call's media is erased already")]
    AlreadyErased,
    #[error("no erase of the call's media was asked for")]
    EraseNotRequested,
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
    /// A video segment folder holds a symlink or a folder, so no fragment of the call was
    /// deleted, and nor was any other file.
    UnsafeFragmentPath,
}

impl ClosedSet for PurgeKept {
    const FIELD: &'static str = "purge_kept";
}
