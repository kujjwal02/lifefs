//! Where a transcript's lines came from, as a note's `transcription`, `transcription_provider`,
//! `transcription_reason`, `transcription_minutes` and `transcription_error` keys say. The
//! projector writes those keys from this type. meeting-capture wrote the same keys, so the mc
//! importer reads them into it and the render of an imported meeting writes them back
//! (decision 99).

use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr};

use crate::{ClosedSet, UnknownVariant, VariantArray};

/// A note's transcription keys. The provider label is `<provider>/<model>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TranscriptionSource {
    /// No `transcription` key: every line is a caption.
    Captions,
    /// `transcription: pending`: captions stood in while speech-to-text was owed.
    Pending {
        provider_label: String,
        reason: Option<FallbackReason>,
    },
    /// `transcription: captions`: the provider refused, so the captions stayed.
    CaptionsKept {
        provider_label: String,
        reason: Option<FallbackReason>,
        error: String,
    },
    /// `transcription: mixed`, or the provider's name when every line came from speech-to-text.
    Speech {
        provider_label: String,
        /// The provider's short name, such as `deepgram`: the label's part before its `/`.
        provider: String,
        reason: FallbackReason,
        speech_min: f64,
        has_caption_lines: bool,
    },
}

/// The `transcription_reason` key: why caption lines were replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum FallbackReason {
    Empty,
    TooFew,
    Failed,
    Sparse,
    OtherLanguage,
    NonEnglishSpeech,
    Garbled,
    Forced,
}

impl ClosedSet for FallbackReason {
    const FIELD: &'static str = "transcription_reason";
}
