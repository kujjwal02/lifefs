//! The pinned speech models: URL, SHA-256 and exact size of each download.

use serde::{Deserialize, Serialize};

/// The models this build can install. The serde name is the folder name under the models
/// directory and the id mrec's catalogue uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ModelId {
    /// Parakeet TDT 0.6B v3, 25 European languages.
    #[serde(rename = "parakeet-tdt-0.6b-v3")]
    ParakeetTdtV3,
    /// Parakeet TDT 110M, English only.
    #[serde(rename = "parakeet-tdt-110m-en")]
    ParakeetTdt110mEn,
    /// Silero voice activity detection.
    #[serde(rename = "silero-vad")]
    SileroVad,
    /// Pyannote segmentation 3.0: who speaks when, up to three speakers per window.
    #[serde(rename = "pyannote-segmentation-3-0")]
    PyannoteSegmentation,
    /// 3D-Speaker CAM++ English: one voice vector per speaker turn.
    #[serde(rename = "3dspeaker-campplus-en")]
    CampplusEn,
}

/// A model id that is not in the catalogue.
#[derive(Debug, thiserror::Error)]
#[error(
    "model id {given:?} is not in the catalogue; valid ids: parakeet-tdt-0.6b-v3, parakeet-tdt-110m-en, silero-vad, pyannote-segmentation-3-0, 3dspeaker-campplus-en"
)]
pub struct UnknownModelId {
    pub given: String,
}

impl ModelId {
    pub const ALL: [Self; 5] = [
        Self::ParakeetTdtV3,
        Self::ParakeetTdt110mEn,
        Self::SileroVad,
        Self::PyannoteSegmentation,
        Self::CampplusEn,
    ];
    /// What `Parakeet::load` needs when nothing is installed yet: the wide-coverage Parakeet and
    /// the VAD.
    pub const SPEECH_SET: [Self; 2] = [Self::ParakeetTdtV3, Self::SileroVad];
    /// What `lifefs_diarize::Pyannote::load` needs. Optional: a call without them still gets
    /// its transcript. The folder and file names match `lifefs_diarize`.
    pub const SPEAKER_SET: [Self; 2] = [Self::PyannoteSegmentation, Self::CampplusEn];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ParakeetTdtV3 => "parakeet-tdt-0.6b-v3",
            Self::ParakeetTdt110mEn => "parakeet-tdt-110m-en",
            Self::SileroVad => "silero-vad",
            Self::PyannoteSegmentation => "pyannote-segmentation-3-0",
            Self::CampplusEn => "3dspeaker-campplus-en",
        }
    }

    /// # Errors
    ///
    /// Returns `UnknownModelId` naming the valid ids.
    pub fn parse(raw: &str) -> Result<Self, UnknownModelId> {
        Self::ALL
            .into_iter()
            .find(|id| id.as_str() == raw)
            .ok_or_else(|| UnknownModelId {
                given: raw.to_owned(),
            })
    }
}

/// What a model does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    Transcription,
    Vad,
    /// Splits audio into speaker turns.
    SpeakerSegmentation,
    /// Turns one speaker turn into a voice vector.
    SpeakerEmbedding,
}

/// How a verified download becomes model files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum Artifact {
    /// Single uncompressed file.
    File {
        /// Installed relative file name.
        name: String,
    },
    /// bzip2 compressed tar with one expected top-level directory.
    TarBz2 {
        /// Required archive root, removed on install.
        root: String,
    },
}

/// One pinned download. Paths are relative to `<models dir>/<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: ModelId,
    /// Human-readable name.
    pub name: String,
    pub kind: ModelKind,
    /// Picker description.
    pub description: String,
    /// ISO 639-1 codes; empty means wide coverage.
    pub languages: Vec<String>,
    /// Pinned HTTPS download.
    pub url: String,
    /// Lowercase SHA-256 of the entire downloaded artifact.
    pub sha256: String,
    /// Exact downloaded byte count.
    pub size: u64,
    /// Archive layout.
    pub artifact: Artifact,
    /// Files required for a usable installation.
    pub files: Vec<String>,
    /// Shown first in its picker.
    pub recommended: bool,
}

/// The embedded, checksum-pinned catalogue.
#[derive(Debug, Clone)]
pub struct ModelCatalogue {
    models: Vec<Model>,
}

impl ModelCatalogue {
    /// The catalogue built into this binary.
    ///
    /// # Errors
    ///
    /// Returns the parse error of a corrupt build.
    pub fn pinned() -> Result<Self, serde_json::Error> {
        Ok(Self {
            models: serde_json::from_str(include_str!("catalogue.json"))?,
        })
    }

    #[must_use]
    pub fn models(&self) -> &[Model] {
        &self.models
    }

    /// The entry for `id`. `None` only in a corrupt build: every `ModelId` has an entry.
    #[must_use]
    pub fn model(&self, id: ModelId) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }
}
