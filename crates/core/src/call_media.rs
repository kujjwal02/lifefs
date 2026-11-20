//! The lifecycle of one call's media files on the Mac, and the manifest that names the files.
//! [`step`] is the only way a [`CallMedia`] state changes. A call's media is deleted only in
//! [`CallMedia::Purged`], which follows a verified archive.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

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

/// Every legal move. [`step`] rejects a move missing from this table, and the docs draw the
/// state diagram from it. `Purged` is a target only from `Archived`, so no path deletes media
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

/// What one file in a call folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum MediaRole {
    /// The muxed video with the mixed audio.
    CallVideo,
    /// Both stems mixed to one audio file.
    MixedAudio,
    /// The local microphone stem.
    LocalStem,
    /// The system audio stem.
    RemoteStem,
    /// The record the finalize job wrote about its run.
    FinalizeRecord,
}

impl ClosedSet for MediaRole {
    const FIELD: &'static str = "media_role";
}

/// One finalized file. `relative_path` is relative to the call folder. `sha256` is lowercase
/// hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MediaFile {
    pub role: MediaRole,
    pub relative_path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The source of a call's video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum VideoPresence {
    /// The call has audio only.
    None,
    /// A recording of the call's window.
    Window,
    /// A recording of the Meet browser tab.
    Tab,
}

impl ClosedSet for VideoPresence {
    const FIELD: &'static str = "video_presence";
}

/// The files of one finalized call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MediaManifest {
    pub files: Vec<MediaFile>,
    pub duration_ms: u64,
    pub video: VideoPresence,
}
