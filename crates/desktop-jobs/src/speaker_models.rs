//! The diarise models as the host holds them. They are an optional install: a Mac that has only
//! the speech model still gets its transcript, its `call.mp4` and its archive.

use std::path::{Path, PathBuf};

use lifefs_diarize::{EmbeddingModelName, Pyannote, PyannoteModels};
use lifefs_stt_local::{InstallError, ModelId, installed_files};
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;

/// The host's diarise models. It loads them when the first call needs its speakers and keeps
/// them for every later call.
pub(crate) struct SpeakerModels {
    folder: PathBuf,
    install: SpeakerModelInstall,
}

/// Pyannote as the host holds it.
enum SpeakerModelInstall {
    /// A model file is not on disk. The user installs the models in Settings.
    NotInstalled,
    Loaded(Pyannote),
}

/// What one diarise step finds of the models.
pub(crate) enum SpeakerModelLookup<'models> {
    Loaded(&'models Pyannote),
    /// A model file is not on disk.
    NotInstalled,
    /// The models folder does not read. Speakers are an extra, so the job runs on without them.
    Unreadable(InstallError),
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
    /// The models folder did not read. The job runs again once the models read and are on disk.
    ModelsUnreadable,
}

impl SpeakerStepSkip {
    /// Whether the job runs again once the models are on disk.
    #[must_use]
    pub(crate) const fn waits_for_models(self) -> bool {
        match self {
            Self::ModelsNotInstalled | Self::ModelsUnreadable => true,
            Self::MediaGone => false,
        }
    }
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
    pub(crate) fn installed(&mut self) -> Result<SpeakerModelLookup<'_>, DesktopJobError> {
        if let SpeakerModelInstall::NotInstalled = self.install {
            match pyannote_models(&self.folder) {
                Ok(Some(models)) => {
                    self.install = SpeakerModelInstall::Loaded(Pyannote::load(models)?);
                }
                Ok(None) => {}
                Err(error) => return Ok(SpeakerModelLookup::Unreadable(error)),
            }
        }
        Ok(match &self.install {
            SpeakerModelInstall::Loaded(pyannote) => SpeakerModelLookup::Loaded(pyannote),
            SpeakerModelInstall::NotInstalled => SpeakerModelLookup::NotInstalled,
        })
    }

    /// Whether the model files are on disk, loaded or not.
    ///
    /// # Errors
    ///
    /// Returns an `InstallError` when the models folder does not read.
    pub(crate) fn are_on_disk(&self) -> Result<bool, InstallError> {
        match self.install {
            SpeakerModelInstall::Loaded(_) => Ok(true),
            SpeakerModelInstall::NotInstalled => Ok(pyannote_models(&self.folder)?.is_some()),
        }
    }
}

/// The installed speaker model files below the models folder `folder`, as `Pyannote::load`
/// takes them. The pinned catalogue names each file, so the installer and the loader cannot
/// disagree. `None` while a model is not complete on disk.
///
/// # Errors
///
/// Returns the `installed_files` error, or `NotInCatalogue` when the catalogue gives a model
/// other than one file.
fn pyannote_models(folder: &Path) -> Result<Option<PyannoteModels>, InstallError> {
    let single_file = |id| -> Result<Option<[PathBuf; 1]>, InstallError> {
        installed_files(folder, id)?
            .map(|files| {
                <[PathBuf; 1]>::try_from(files).map_err(|_| InstallError::NotInCatalogue(id))
            })
            .transpose()
    };
    let (Some([segmentation]), Some([embedding])) = (
        single_file(ModelId::PyannoteSegmentation)?,
        single_file(ModelId::CampplusEn)?,
    ) else {
        return Ok(None);
    };
    Ok(Some(PyannoteModels {
        segmentation,
        embedding,
        embedding_model: EmbeddingModelName::new(ModelId::CampplusEn.as_str()),
    }))
}
