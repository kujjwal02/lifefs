//! The call language of a job and the speech route it picks (decision 62). Both are fixed at the
//! job's first transcribe run and pinned in the call folder: a setting changed, or a model
//! installed or removed, between two runs of one job must not mix two routes in one transcript.

use std::path::Path;

use lifefs_settings::{CallLanguage, DesktopSettings};
use lifefs_stt_local::{InstallError, ModelCatalogue, ModelId, Parakeet, parakeet_to_load};
use serde::{Deserialize, Serialize};

use crate::engines::{is_detector_installed, is_local_model_installed};
use crate::error::DesktopJobError;
use crate::step_record::{LANGUAGE_FILE_NAME, save_record, saved_record};

/// Where a call's windows are heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechRoute {
    /// Parakeet covers the language. Deepgram hears only a window where Parakeet found speech
    /// and no words.
    OnMac,
    /// Parakeet covers the language and Deepgram does not take it, so a window Parakeet put no
    /// words to keeps none.
    OnMacOnly,
    /// Parakeet does not cover the language. Every window with speech goes to Deepgram; the
    /// Mac's voice detector still decides what is speech, so silence is never sent.
    Deepgram,
}

impl SpeechRoute {
    /// The route's name, for the log.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::OnMac => "on_mac",
            Self::OnMacOnly => "on_mac_only",
            Self::Deepgram => "deepgram",
        }
    }

    /// Whether Deepgram hears a window Parakeet found speech in and put no words to.
    pub(crate) const fn falls_back_to_deepgram(self) -> bool {
        match self {
            Self::OnMac => true,
            Self::OnMacOnly | Self::Deepgram => false,
        }
    }

    /// Whether the route needs Parakeet to put words to the language.
    const fn hears_on_mac(self) -> bool {
        match self {
            Self::OnMac | Self::OnMacOnly => true,
            Self::Deepgram => false,
        }
    }
}

/// The language and route a call's transcript is made in.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct CallSpeech {
    pub language: CallLanguage,
    pub route: SpeechRoute,
}

/// The language and route pinned in `folder`, or the ones the setting in `desktop_settings` and
/// the loaded model give now, which are then pinned. With no settings file the host has no
/// setting to read and takes English. With no Parakeet loaded, only a language Parakeet v3 does
/// not cover gets a route: any other waits for the model rather than going to Deepgram.
///
/// # Errors
///
/// Returns `LanguageNeedsLocalModel` when the loaded model does not cover a language the route
/// needs it for, `SpeechModelNotInstalled` when the route needs Parakeet and none is loaded,
/// `Settings` when the settings file does not read, `UnreadableRecord` for a pin this build
/// cannot read, or `WriteFile` when the pin cannot be saved.
pub(crate) fn pinned_speech(
    folder: &Path,
    desktop_settings: Option<&Path>,
    parakeet: Option<&Parakeet>,
) -> Result<CallSpeech, DesktopJobError> {
    if let Some(pinned) = saved_record::<CallSpeech>(folder, LANGUAGE_FILE_NAME)? {
        // The model loaded now may not be the one the route was picked with.
        if pinned.route.hears_on_mac() {
            match parakeet {
                None => return Err(DesktopJobError::SpeechModelNotInstalled),
                Some(parakeet) if !parakeet.covers(pinned.language.code()) => {
                    return Err(needs_local_model(pinned.language));
                }
                Some(_) => {}
            }
        }
        return Ok(pinned);
    }
    let language = match desktop_settings {
        Some(path) => DesktopSettings::load(path)?.call_language,
        None => CallLanguage::default(),
    };
    let is_covered_on_mac = match parakeet {
        Some(parakeet) => parakeet.covers(language.code()),
        None if is_parakeet_language(language) => {
            return Err(DesktopJobError::SpeechModelNotInstalled);
        }
        None => false,
    };
    let route = route_of(language, is_covered_on_mac).ok_or_else(|| needs_local_model(language))?;
    let speech = CallSpeech { language, route };
    save_record(folder, LANGUAGE_FILE_NAME, &speech)?;
    Ok(speech)
}

const fn needs_local_model(language: CallLanguage) -> DesktopJobError {
    DesktopJobError::LanguageNeedsLocalModel {
        language: language.code(),
    }
}

/// Whether Parakeet v3, the widest model, covers `language`. A catalogue that does not read
/// counts as covered, so no call goes to Deepgram on a guess.
fn is_parakeet_language(language: CallLanguage) -> bool {
    ModelCatalogue::pinned().map_or(true, |catalogue| {
        catalogue
            .model(ModelId::ParakeetTdtV3)
            .is_none_or(|entry| entry.languages.iter().any(|code| code == language.code()))
    })
}

/// The route for `language` when the loaded Parakeet model covers it or not. `None` when
/// neither Parakeet nor Deepgram takes it.
const fn route_of(language: CallLanguage, is_covered_on_mac: bool) -> Option<SpeechRoute> {
    match (is_covered_on_mac, language.deepgram_code().is_some()) {
        (true, true) => Some(SpeechRoute::OnMac),
        (true, false) => Some(SpeechRoute::OnMacOnly),
        (false, true) => Some(SpeechRoute::Deepgram),
        (false, false) => None,
    }
}

/// Where the next call in a language is heard, for the Settings pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextCallRoute {
    Route(SpeechRoute),
    /// The model the language needs is not on disk: the VAD for any route, and Parakeet for a
    /// language Parakeet v3 covers.
    NeedsSpeechModel,
    /// The installed model does not cover the language and Deepgram does not take it.
    NeedsMultilingualModel,
    /// The models folder or the catalogue did not read, so the route is unknown. The next job
    /// fails as `models_unreadable`.
    ModelsUnreadable,
}

/// The route the next call in `language` takes with the models in `models_dir`, by the rule
/// `pinned_speech` pins: the model `Parakeet::load` picks, then `route_of`. The host loads that
/// model again before its next job when an install changed the pick.
#[must_use]
pub fn next_call_route(language: CallLanguage, models_dir: &Path) -> NextCallRoute {
    on_disk_route(language, models_dir).unwrap_or_else(|error| {
        tracing::warn!(
            error.kind = error.kind(),
            "the models folder did not read; the call route is unknown"
        );
        NextCallRoute::ModelsUnreadable
    })
}

fn on_disk_route(
    language: CallLanguage,
    models_dir: &Path,
) -> Result<NextCallRoute, DesktopJobError> {
    if !is_local_model_installed(models_dir)? {
        let is_deepgram_only = !is_parakeet_language(language)
            && language.deepgram_code().is_some()
            && is_detector_installed(models_dir)?;
        return Ok(if is_deepgram_only {
            NextCallRoute::Route(SpeechRoute::Deepgram)
        } else {
            NextCallRoute::NeedsSpeechModel
        });
    }
    let Some(model) = parakeet_to_load(models_dir).map_err(DesktopJobError::ModelFiles)? else {
        return Ok(NextCallRoute::NeedsSpeechModel);
    };
    let catalogue = ModelCatalogue::pinned()
        .map_err(|error| DesktopJobError::ModelFiles(InstallError::Catalogue(error)))?;
    let entry =
        catalogue
            .model(model)
            .ok_or(DesktopJobError::ModelFiles(InstallError::NotInCatalogue(
                model,
            )))?;
    let is_covered_on_mac = entry.languages.iter().any(|code| code == language.code());
    Ok(route_of(language, is_covered_on_mac)
        .map_or(NextCallRoute::NeedsMultilingualModel, NextCallRoute::Route))
}
