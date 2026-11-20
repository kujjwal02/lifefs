//! The audio a call folder's tab video pairs with, read from the capture helper's `audio.json`.
//! The helper and the native host share no channel but the call folder, and the helper writes
//! `audio.json` whole, through a rename, at each segment start.

use std::path::Path;

use stem_writer::AudioManifest;

use super::AudioPairing;
use crate::VideoWriterError;

/// The audio segment open now in a call folder, and the call's log id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderAudio {
    pub pairing: AudioPairing,
    /// The id the capture helper logs the call under (decision 78), never its call key.
    pub log_id: String,
}

impl FolderAudio {
    /// The newest segment `audio.json` lists. `None` while the audio has not started: no
    /// `audio.json`, no segment, or a newest segment with no clock reading or call id, which only
    /// a repair from the files alone leaves.
    ///
    /// # Errors
    ///
    /// Fails when `audio.json` cannot be read or is not a manifest this build reads.
    pub fn read(folder: &Path) -> Result<Option<Self>, VideoWriterError> {
        if !folder.join(stem_writer::MANIFEST_FILE_NAME).exists() {
            return Ok(None);
        }
        let manifest = AudioManifest::load(folder)?;
        let Some(newest) = manifest
            .segments
            .iter()
            .max_by_key(|segment| segment.number)
        else {
            return Ok(None);
        };
        let (Some(clock), Some(log_id)) = (newest.clock.as_ref(), newest.call_id.clone()) else {
            return Ok(None);
        };
        Ok(Some(Self {
            pairing: AudioPairing {
                segment: newest.number,
                awake_since: clock.utc,
            },
            log_id,
        }))
    }
}
