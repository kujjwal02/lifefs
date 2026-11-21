//! A call's manifest in every `CallMediaView` reply: core's `MediaManifest` with each stem file's
//! segment added. The stored manifest keeps the four facts its observation carried. The player
//! reads the segment, so it never parses a stem file name; the desktop purge reads the reply as
//! core's `MediaManifest` and ignores the extra key.

use lifefs_core::{MediaFile, MediaManifest, VideoPresence};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaManifestView {
    pub files: Vec<MediaFileView>,
    pub duration_ms: u64,
    pub video: VideoPresence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaFileView {
    #[serde(flatten)]
    pub file: MediaFile,
    /// A stem file's segment, counted from 1. Absent for every other role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<u32>,
}

impl From<MediaManifest> for MediaManifestView {
    fn from(manifest: MediaManifest) -> Self {
        Self {
            files: manifest
                .files
                .into_iter()
                .map(|file| MediaFileView {
                    segment: file.segment(),
                    file,
                })
                .collect(),
            duration_ms: manifest.duration_ms,
            video: manifest.video,
        }
    }
}
