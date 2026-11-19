//! The diarise models as the host holds them. They are an optional install: a Mac that has only
//! the speech model still gets its transcript, its `call.mp4` and its archive.

use std::path::PathBuf;

use lifefs_diarize::{DiarizeError, Pyannote};

use crate::error::DesktopJobError;

/// The host's diarise models. It loads them when the first call needs its speakers and keeps
/// them for every later call.
pub struct SpeakerModels {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakerStep {
    /// The `Diarization` line is in the outbox.
    Diarized,
    /// The step did not run and wrote no line. The job is done all the same.
    Skipped { reason: SpeakerStepSkip },
}

/// Why the diarise step did not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakerStepSkip {
    ModelsNotInstalled,
}

impl SpeakerModels {
    /// The models in `folder`, the host's `--models` folder. Loads nothing.
    #[must_use]
    pub fn new(folder: PathBuf) -> Self {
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
        if let SpeakerModelInstall::NotInstalled = self.install {
            match Pyannote::load(&self.folder) {
                Ok(pyannote) => self.install = SpeakerModelInstall::Loaded(pyannote),
                // The loader's error for a model file that is not on disk.
                Err(error) if error == DiarizeError::InvalidModelPath => {}
                Err(error) => return Err(DesktopJobError::Diarize(error)),
            }
        }
        Ok(&self.install)
    }
}
