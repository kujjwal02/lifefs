//! The call language of a job and the speech route it picks (decision 62). Both are fixed at the
//! job's first transcribe run and pinned in the call folder: a setting changed, or a model
//! installed or removed, between two runs of one job must not mix two routes in one transcript.
//!
//! The provider of a call without captions (decision 151) is read at each run, never pinned.
//! Under `local` a pinned route never reaches Deepgram, whichever build pinned it: `OnMac` is
//! heard as `OnMacOnly`, and a `Deepgram` route waits for the owner.

use std::path::Path;

use lifefs_settings::{CallLanguage, DesktopSettings, TranscriptionProvider};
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
    /// Parakeet covers the language, and Deepgram does not take it or the provider is `local`,
    /// so a window Parakeet put no words to keeps none.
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

/// The language and route pinned in `folder`, or the ones the setting in `desktop_settings`,
/// the loaded model and `provider` give now, which are then pinned. With no settings file the
/// host has no setting to read and takes English. With no Parakeet loaded, only a language
/// Parakeet v3 does not cover gets a route: any other waits for the model rather than going to
/// Deepgram. With `provider` `local`, Deepgram hears nothing.
///
/// # Errors
///
/// Returns `LanguageNeedsLocalModel` when the loaded model does not cover a language the route
/// needs it for, `LanguageNeedsDeepgram` for a language only Deepgram takes on provider `local`,
/// `SpeechModelNotInstalled` when the route needs Parakeet and none is loaded,
/// `Settings` when the settings file does not read, `UnreadableRecord` for a pin this build
/// cannot read, or `WriteFile` when the pin cannot be saved.
pub(crate) fn pinned_speech(
    folder: &Path,
    desktop_settings: Option<&Path>,
    parakeet: Option<&Parakeet>,
    provider: TranscriptionProvider,
) -> Result<CallSpeech, DesktopJobError> {
    if let Some(pinned) = saved_speech(folder, parakeet, provider)? {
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
    let route = route_of(language, is_covered_on_mac, provider).map_err(|gap| match gap {
        RouteGap::NeedsMultilingualModel => needs_local_model(language),
        RouteGap::NeedsDeepgram => needs_deepgram(language),
    })?;
    let speech = CallSpeech { language, route };
    save_record(folder, LANGUAGE_FILE_NAME, &speech)?;
    Ok(speech)
}

/// The language pinned in `folder` and the route it is heard on with `provider`, or `None` when
/// no transcribe run pinned them.
///
/// # Errors
///
/// As [`pinned_speech`], for a pin the loaded model or `provider` cannot hear, or this build
/// cannot read.
pub(crate) fn saved_speech(
    folder: &Path,
    parakeet: Option<&Parakeet>,
    provider: TranscriptionProvider,
) -> Result<Option<CallSpeech>, DesktopJobError> {
    let Some(pinned) = saved_record::<CallSpeech>(folder, LANGUAGE_FILE_NAME)? else {
        return Ok(None);
    };
    let route = route_on(pinned.route, provider).ok_or_else(|| needs_deepgram(pinned.language))?;
    // The model loaded now may not be the one the route was picked with.
    if route.hears_on_mac() {
        match parakeet {
            None => return Err(DesktopJobError::SpeechModelNotInstalled),
            Some(parakeet) if !parakeet.covers(pinned.language.code()) => {
                return Err(needs_local_model(pinned.language));
            }
            Some(_) => {}
        }
    }
    Ok(Some(CallSpeech {
        language: pinned.language,
        route,
    }))
}

/// The route a pinned `route` is heard on with `provider`. `None` when only Deepgram can hear it
/// and the provider is `local`.
const fn route_on(route: SpeechRoute, provider: TranscriptionProvider) -> Option<SpeechRoute> {
    match (provider, route) {
        (TranscriptionProvider::Deepgram, _) => Some(route),
        (TranscriptionProvider::Local, SpeechRoute::OnMac | SpeechRoute::OnMacOnly) => {
            Some(SpeechRoute::OnMacOnly)
        }
        (TranscriptionProvider::Local, SpeechRoute::Deepgram) => None,
    }
}

const fn needs_deepgram(language: CallLanguage) -> DesktopJobError {
    DesktopJobError::LanguageNeedsDeepgram {
        language: language.code(),
    }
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

/// Why no engine `provider` allows can hear a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteGap {
    /// Parakeet v3 covers the language and the loaded model does not.
    NeedsMultilingualModel,
    /// Only Deepgram takes the language, and the provider is `local`.
    NeedsDeepgram,
}

/// The route for `language` when the loaded Parakeet model covers it or not, on `provider`.
fn route_of(
    language: CallLanguage,
    is_covered_on_mac: bool,
    provider: TranscriptionProvider,
) -> Result<SpeechRoute, RouteGap> {
    match provider {
        TranscriptionProvider::Local => {
            if is_covered_on_mac {
                Ok(SpeechRoute::OnMacOnly)
            } else if is_parakeet_language(language) {
                Err(RouteGap::NeedsMultilingualModel)
            } else {
                Err(RouteGap::NeedsDeepgram)
            }
        }
        TranscriptionProvider::Deepgram => {
            match (is_covered_on_mac, language.deepgram_code().is_some()) {
                (true, true) => Ok(SpeechRoute::OnMac),
                (true, false) => Ok(SpeechRoute::OnMacOnly),
                (false, true) => Ok(SpeechRoute::Deepgram),
                (false, false) => Err(RouteGap::NeedsMultilingualModel),
            }
        }
    }
}

/// Where the next call in a language is heard, for the Settings pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextCallRoute {
    Route(SpeechRoute),
    /// The model the language needs is not on disk: the VAD for any route, and Parakeet for a
    /// language Parakeet v3 covers.
    NeedsSpeechModel,
    /// The installed model does not cover the language, and Deepgram does not take it or the
    /// provider is `local`.
    NeedsMultilingualModel,
    /// Only Deepgram takes the language, and the provider is `local`.
    NeedsDeepgram,
    /// The models folder or the catalogue did not read, so the route is unknown. The next job
    /// fails as `models_unreadable`.
    ModelsUnreadable,
}

/// The route the next call without captions in `language` takes with the models in
/// `models_dir` on `provider`, by the rule `pinned_speech` pins: the model `Parakeet::load`
/// picks, then `route_of`. The host loads that model again before its next job when an install
/// changed the pick.
#[must_use]
pub fn next_call_route(
    language: CallLanguage,
    models_dir: &Path,
    provider: TranscriptionProvider,
) -> NextCallRoute {
    on_disk_route(language, models_dir, provider).unwrap_or_else(|error| {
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
    provider: TranscriptionProvider,
) -> Result<NextCallRoute, DesktopJobError> {
    if !is_local_model_installed(models_dir)? {
        if is_parakeet_language(language) {
            return Ok(NextCallRoute::NeedsSpeechModel);
        }
        return Ok(match provider {
            TranscriptionProvider::Local => NextCallRoute::NeedsDeepgram,
            TranscriptionProvider::Deepgram => {
                if language.deepgram_code().is_some() && is_detector_installed(models_dir)? {
                    NextCallRoute::Route(SpeechRoute::Deepgram)
                } else {
                    NextCallRoute::NeedsSpeechModel
                }
            }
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
    Ok(match route_of(language, is_covered_on_mac, provider) {
        Ok(route) => NextCallRoute::Route(route),
        Err(RouteGap::NeedsMultilingualModel) => NextCallRoute::NeedsMultilingualModel,
        Err(RouteGap::NeedsDeepgram) => NextCallRoute::NeedsDeepgram,
    })
}
