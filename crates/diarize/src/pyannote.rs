//! The one public entry: pyannote segmentation plus CAM++ voice vectors for one WAV stem.

use std::path::Path;

use lifefs_core::speaker::{SpeakerTurn, VoiceEmbedding};

use crate::DiarizeError;

/// Loaded pyannote diarizer with its embedding extractor.
pub struct Pyannote;

impl Pyannote {
    /// Load both models from the local models folder. Blocking, no network access.
    pub fn load(models: &Path) -> Result<Self, DiarizeError> {
        let _ = models;
        todo!()
    }

    /// Speaker turns in milliseconds from the start of the stem, and one voice vector per speaker.
    pub fn separate(
        &self,
        stem: &Path,
    ) -> Result<(Vec<SpeakerTurn>, Vec<VoiceEmbedding>), DiarizeError> {
        let _ = stem;
        todo!()
    }
}
