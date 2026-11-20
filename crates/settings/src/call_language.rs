//! The language of this Mac's calls (decision 62). The job host reads it at a call's first
//! transcribe run: a language the installed Parakeet model covers runs on the Mac, and any other
//! goes to Deepgram for the whole call. Maltese runs on the Mac only, as Deepgram lacks it.

use serde::{Deserialize, Serialize};

/// The 25 languages of Parakeet TDT 0.6B v3, then the languages only Deepgram takes. The serde
/// name is the ISO 639-1 code the model catalogue lists, or `multi`. Deepgram takes the same
/// code for every language but Maltese.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CallLanguage {
    #[serde(rename = "bg")]
    Bulgarian,
    #[serde(rename = "hr")]
    Croatian,
    #[serde(rename = "cs")]
    Czech,
    #[serde(rename = "da")]
    Danish,
    #[serde(rename = "nl")]
    Dutch,
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "et")]
    Estonian,
    #[serde(rename = "fi")]
    Finnish,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "de")]
    German,
    #[serde(rename = "el")]
    Greek,
    #[serde(rename = "hu")]
    Hungarian,
    #[serde(rename = "it")]
    Italian,
    #[serde(rename = "lv")]
    Latvian,
    #[serde(rename = "lt")]
    Lithuanian,
    #[serde(rename = "mt")]
    Maltese,
    #[serde(rename = "pl")]
    Polish,
    #[serde(rename = "pt")]
    Portuguese,
    #[serde(rename = "ro")]
    Romanian,
    #[serde(rename = "sk")]
    Slovak,
    #[serde(rename = "sl")]
    Slovenian,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "sv")]
    Swedish,
    #[serde(rename = "ru")]
    Russian,
    #[serde(rename = "uk")]
    Ukrainian,
    #[serde(rename = "hi")]
    Hindi,
    /// Several languages in one call, such as Hindi and English. Deepgram's `multi` mode.
    #[serde(rename = "multi")]
    Multilingual,
}

impl CallLanguage {
    /// The code Deepgram's `language` option takes, or `None` for Maltese: nova-3 lists no
    /// Maltese model, so a Maltese call is heard on the Mac alone.
    #[must_use]
    pub const fn deepgram_code(self) -> Option<&'static str> {
        match self {
            Self::Maltese => None,
            Self::Bulgarian
            | Self::Croatian
            | Self::Czech
            | Self::Danish
            | Self::Dutch
            | Self::English
            | Self::Estonian
            | Self::Finnish
            | Self::French
            | Self::German
            | Self::Greek
            | Self::Hungarian
            | Self::Italian
            | Self::Latvian
            | Self::Lithuanian
            | Self::Polish
            | Self::Portuguese
            | Self::Romanian
            | Self::Slovak
            | Self::Slovenian
            | Self::Spanish
            | Self::Swedish
            | Self::Russian
            | Self::Ukrainian
            | Self::Hindi
            | Self::Multilingual => Some(self.code()),
        }
    }

    /// The serde name: an ISO 639-1 code, or `multi`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Bulgarian => "bg",
            Self::Croatian => "hr",
            Self::Czech => "cs",
            Self::Danish => "da",
            Self::Dutch => "nl",
            Self::English => "en",
            Self::Estonian => "et",
            Self::Finnish => "fi",
            Self::French => "fr",
            Self::German => "de",
            Self::Greek => "el",
            Self::Hungarian => "hu",
            Self::Italian => "it",
            Self::Latvian => "lv",
            Self::Lithuanian => "lt",
            Self::Maltese => "mt",
            Self::Polish => "pl",
            Self::Portuguese => "pt",
            Self::Romanian => "ro",
            Self::Slovak => "sk",
            Self::Slovenian => "sl",
            Self::Spanish => "es",
            Self::Swedish => "sv",
            Self::Russian => "ru",
            Self::Ukrainian => "uk",
            Self::Hindi => "hi",
            Self::Multilingual => "multi",
        }
    }
}
