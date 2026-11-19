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

/// An event the current state does not accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("call media in state {current} does not accept event {event}")]
pub struct CallMediaError {
    pub current: CallMedia,
    pub event: CallMediaEvent,
}

/// Every allowed transition as (from, event, to). `Purged` appears as a target only from
/// `Archived`, so no path deletes media that Drive has not verified.
pub const CALL_MEDIA_TRANSITIONS: &[(CallMedia, CallMediaEvent, CallMedia)] = &[
    (
        CallMedia::Stems,
        CallMediaEvent::FinalizeStarted,
        CallMedia::Finalizing,
    ),
    (
        CallMedia::Finalizing,
        CallMediaEvent::FinalizeSucceeded,
        CallMedia::Finalized,
    ),
    (
        CallMedia::Finalizing,
        CallMediaEvent::FinalizeFailed,
        CallMedia::FinalizeFailed,
    ),
    // A failed finalize job can be queued again.
    (
        CallMedia::FinalizeFailed,
        CallMediaEvent::FinalizeStarted,
        CallMedia::Finalizing,
    ),
    (
        CallMedia::Finalized,
        CallMediaEvent::ArchiveVerified,
        CallMedia::Archived,
    ),
    (
        CallMedia::Archived,
        CallMediaEvent::Restored,
        CallMedia::Archived,
    ),
    (
        CallMedia::Archived,
        CallMediaEvent::PurgeDue,
        CallMedia::Purged,
    ),
    // A restore after a purge puts the files back on disk next to the Drive copy.
    (
        CallMedia::Purged,
        CallMediaEvent::Restored,
        CallMedia::Archived,
    ),
];

/// # Errors
/// Returns [`CallMediaError`] when `current` does not accept `event`.
pub fn step(current: &CallMedia, event: &CallMediaEvent) -> Result<CallMedia, CallMediaError> {
    CALL_MEDIA_TRANSITIONS
        .iter()
        .find(|(from, accepted, _)| from == current && accepted == event)
        .map(|(_, _, next)| *next)
        .ok_or(CallMediaError {
            current: *current,
            event: *event,
        })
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
