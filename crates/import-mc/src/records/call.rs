use jiff::Timestamp;
use lifefs_core::DriveFileId;
use serde::Serialize;

use crate::digest::Sha256Digest;

/// One file from a call folder's `stt/`: a saved provider reply, or a choice mc made from them.
/// Never sent again: 54 calls keep their media on Drive only, and a new request bills again.
pub struct SttCacheRecord {
    pub call_folder: String,
    pub file_name: String,
    pub artifact: SttArtifact,
    /// Replies only. A later STT run looks a reply up by this key.
    pub cache_key: Option<SttCacheKey>,
    /// The exact file text.
    pub raw: String,
    /// SHA-256 of `raw`.
    pub content_sha256: Sha256Digest,
}

/// What a reply was asked with: the request options and the samples sent.
pub struct SttCacheKey {
    /// Provider and options, such as `deepgram?model=nova-3&...`.
    pub request_key: String,
    /// `None` for a reply saved before mc recorded it; such a reply never matches a new cut.
    pub samples_sha256: Option<Sha256Digest>,
    /// The encoded audio file sent.
    pub audio_sha256: Sha256Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "artifact", rename_all = "snake_case")]
pub enum SttArtifact {
    /// `w<NNN>-<side>.json`: one window of one stem.
    WindowReply { window: u16, side: StemSide },
    /// `clips-<side>.json`: the language check clips of one stem.
    ClipReply { side: StemSide },
    /// `choice.json`: which transcript the call used, and why.
    Choice,
    /// `coherence.json`: the model's verdict on a fallback transcript.
    Coherence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StemSide {
    Mic,
    Remote,
}

/// Where a call folder's media is: on this disk, on Drive, or both. Files stay in place until
/// cutover stage 6.
#[derive(Serialize)]
pub struct MediaIndexRecord {
    /// The call id, as in `meetingcapture://call/<folder>/...` links.
    pub call_folder: String,
    pub archive: CallArchive,
    /// Sorted by `relative_path`.
    pub files: Vec<MediaFile>,
}

/// mc's `drive.json` state for the folder.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallArchive {
    /// No `drive.json`: finalized, never archived.
    LocalOnly,
    Uploading,
    /// Every planned file is on Drive; local copies may remain.
    Uploaded,
    /// The local copies of archived files are gone.
    MediaDeleted {
        deleted_at: Timestamp,
    },
}

#[derive(Serialize)]
pub struct MediaFile {
    /// Under the call folder, `/`-separated, such as `001-video/00042.m4s`.
    pub relative_path: String,
    pub role: MediaRole,
    pub placement: MediaPlacement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaRole {
    MicStem,
    RemoteStem,
    CallVideo,
    VideoFragment,
    VideoInit,
    VideoPlaylist,
    AudioManifest,
    VideoManifest,
    FinalizeRecord,
    DriveRecord,
    FirstSeenRecord,
}

#[derive(Serialize)]
#[serde(tag = "placement", rename_all = "snake_case")]
pub enum MediaPlacement {
    Local {
        size_bytes: u64,
    },
    Drive {
        copy: DriveCopy,
    },
    LocalAndDrive {
        size_bytes: u64,
        copy: DriveCopy,
    },
    /// A stem deleted with the video that mixed it. Only the video's Drive copy holds it.
    InVideoMix,
}

/// One file's Drive copy, from `drive.json`.
#[derive(Serialize)]
pub struct DriveCopy {
    pub account: String,
    pub file_id: DriveFileId,
    pub drive_name: String,
    pub size_bytes: u64,
    pub md5: String,
    pub web_view_link: Option<String>,
}
