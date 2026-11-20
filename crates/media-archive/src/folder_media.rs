//! What a call folder holds for a person to open: the video, the audio stems, and the purge
//! record that says when the media went. From mc `crates/call-folder/src/media.rs`; these do IO,
//! so they live here and not in `lifefs-core` (decision 60). The media link types stay in core.

use std::collections::BTreeMap;
use std::path::Path;

use jiff::Timestamp;
use lifefs_call_finalize::OUTPUT_FILE_NAME;
use lifefs_core::{Stem, VariantArray as _};
use stem_writer::stem_file_name;
use serde::{Deserialize, Serialize};

/// In each purged call folder.
pub const PURGE_RECORD_FILE_NAME: &str = "media-purge.json";

/// Raised when the purge record changes in a way an older reader would misread.
pub const PURGE_RECORD_SCHEMA_VERSION: u32 = 1;

/// Written into the call folder by the purge before it deletes anything, so the folder still
/// says what it held and when the media went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeRecord {
    pub schema_version: u32,
    pub purged_at: Timestamp,
    pub call_ended_at: Timestamp,
}

impl PurgeRecord {
    #[must_use]
    pub const fn new(purged_at: Timestamp, call_ended_at: Timestamp) -> Self {
        Self {
            schema_version: PURGE_RECORD_SCHEMA_VERSION,
            purged_at,
            call_ended_at,
        }
    }

    /// The folder's purge record. A missing, unreadable or newer record counts as none.
    #[must_use]
    pub fn read(folder: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(folder.join(PURGE_RECORD_FILE_NAME)).ok()?;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|record| record.schema_version <= PURGE_RECORD_SCHEMA_VERSION)
    }

    /// Writes the record into `folder` and syncs it, so it is on disk before the first delete.
    ///
    /// # Errors
    /// Fails when the file cannot be written.
    pub fn write(&self, folder: &Path) -> std::io::Result<()> {
        let text = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let path = folder.join(PURGE_RECORD_FILE_NAME);
        std::fs::write(&path, text)?;
        std::fs::File::open(&path)?.sync_all()
    }
}

/// The video of a call folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallVideo {
    Kept {
        bytes: u64,
    },
    Purged {
        purged_at: Timestamp,
    },
    /// No video was recorded, or finalize has not written it yet.
    Missing,
}

/// The stems one recording segment left. A call restarted midway has several segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSegment {
    pub number: u32,
    /// In [`Stem::VARIANTS`] order.
    pub stems: Vec<Stem>,
}

/// What a call folder holds for a person to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFolderMedia {
    pub video: CallVideo,
    /// In segment order.
    pub audio_segments: Vec<AudioSegment>,
}

impl CallFolderMedia {
    /// Lists the folder's video and stems.
    ///
    /// # Errors
    /// Fails when the folder cannot be listed, `NotFound` included.
    pub fn scan(folder: &Path) -> std::io::Result<Self> {
        let mut video_bytes = None;
        let mut segments: BTreeMap<u32, Vec<Stem>> = BTreeMap::new();
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            if file_name == OUTPUT_FILE_NAME {
                // A purge or a finalize may remove the file between the listing and this read.
                match entry.metadata() {
                    Ok(metadata) => video_bytes = Some(metadata.len()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                continue;
            }
            if let Some((number, stem)) = stem_of(file_name) {
                segments.entry(number).or_default().push(stem);
            }
        }
        let video = match (video_bytes, PurgeRecord::read(folder)) {
            (Some(bytes), _) => CallVideo::Kept { bytes },
            (None, Some(record)) => CallVideo::Purged {
                purged_at: record.purged_at,
            },
            (None, None) => CallVideo::Missing,
        };
        let audio_segments = segments
            .into_iter()
            .map(|(number, mut stems)| {
                stems.sort_unstable();
                AudioSegment { number, stems }
            })
            .collect();
        Ok(Self {
            video,
            audio_segments,
        })
    }
}

/// The segment and stem of a stem file name: `001-mic.wav` is segment 1's local stem. Only a
/// name the stem writer would give counts, so each link a note gets opens the file it was built
/// from.
#[must_use]
pub fn stem_of(file_name: &str) -> Option<(u32, Stem)> {
    let (number, _) = file_name.split_once('-')?;
    let number: u32 = number.parse().ok().filter(|number| *number > 0)?;
    Stem::VARIANTS
        .iter()
        .copied()
        .find(|&stem| stem_file_name(number, writer_stem(stem)) == file_name)
        .map(|stem| (number, stem))
}

/// The stem writer names files by its own stem type.
fn writer_stem(stem: Stem) -> stem_timing::Stem {
    match stem {
        Stem::Local => stem_timing::Stem::Mic,
        Stem::Remote => stem_timing::Stem::Remote,
    }
}
