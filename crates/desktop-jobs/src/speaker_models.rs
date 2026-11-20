//! The diarise models as the host holds them. They are an optional install: a Mac that has only
//! the speech model still gets its transcript, its `call.mp4` and its archive.

use std::path::PathBuf;

use lifefs_diarize::{Pyannote, models_installed};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;

/// The host's diarise models. It loads them when the first call needs its speakers and keeps
/// them for every later call.
pub(crate) struct SpeakerModels {
    folder: PathBuf,
    install: SpeakerModelInstall,
}

/// Pyannote as the host holds it.
pub(crate) enum SpeakerModelInstall {
    /// A model file is not on disk. The user installs the models in Settings.
    NotInstalled,
    Loaded(Pyannote),
}

/// What the diarise step did for one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum SpeakerStep {
    /// The `Diarization` line is in the outbox.
    Diarized,
    /// The step did not run and wrote no line. The job is done all the same.
    Skipped { reason: SpeakerStepSkip },
}

/// Why the diarise step did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerStepSkip {
    /// The models were not on disk. The job runs again once they are.
    ModelsNotInstalled,
    /// The models came after the call's stems were deleted, as by a purge. Nothing is left to
    /// diarise.
    MediaGone,
}

impl SpeakerModels {
    /// The models in `folder`, the host's `--models` folder. Loads nothing.
    #[must_use]
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            install: SpeakerModelInstall::NotInstalled,
        }
    }

    /// The models, loaded now when an earlier call found them missing. A missing file is looked
    /// for again at each call, so an install needs no host restart. Blocks for seconds on the
    /// first load.
    ///
    /// # Errors
    ///
    /// Returns `Diarize` when the model files are on disk and do not load.
    pub(crate) fn installed(&mut self) -> Result<&SpeakerModelInstall, DesktopJobError> {
        if let SpeakerModelInstall::NotInstalled = self.install
            && models_installed(&self.folder)
        {
            self.install = SpeakerModelInstall::Loaded(Pyannote::load(&self.folder)?);
        }
        Ok(&self.install)
    }

    /// Whether the model files are on disk, loaded or not.
    #[must_use]
    pub(crate) fn are_on_disk(&self) -> bool {
        match self.install {
            SpeakerModelInstall::Loaded(_) => true,
            SpeakerModelInstall::NotInstalled => models_installed(&self.folder),
        }
    }
}
