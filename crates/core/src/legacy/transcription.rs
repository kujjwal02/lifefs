//! How meeting-capture transcribed a meeting, as the front matter of the note it wrote says:
//! `transcription`, `transcription_provider`, `transcription_reason`, `transcription_minutes`
//! and `transcription_error`. lifefs's projector writes the same keys, so the mc importer reads
//! them into this type and the render of an imported meeting writes them back (decision 99).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr};

use crate::{ClosedSet, UnknownVariant, VariantArray};

/// One mc note's transcription keys. The provider label is mc's `<provider>/<model>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LegacyTranscription {
    /// No `transcription` key: every line is a caption.
    Captions,
    /// `transcription: pending`: captions stood in while speech-to-text was owed.
    Pending {
        provider_label: String,
        reason: Option<LegacySttReason>,
    },
    /// `transcription: captions`: the provider refused, so the captions stayed.
    CaptionsKept {
        provider_label: String,
        reason: Option<LegacySttReason>,
        error: String,
    },
    /// `transcription: mixed`, or the provider's name when every line came from speech-to-text.
    Speech {
        provider_label: String,
        /// The provider's short name, such as `deepgram`: the label's part before its `/`.
        provider: String,
        reason: LegacySttReason,
        speech_min: f64,
        has_caption_lines: bool,
    },
}

/// mc's `transcription_reason`: why caption lines were replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum LegacySttReason {
    Empty,
    TooFew,
    Failed,
    Sparse,
    OtherLanguage,
    NonEnglishSpeech,
    Garbled,
    Forced,
}

impl ClosedSet for LegacySttReason {
    const FIELD: &'static str = "transcription_reason";
}
