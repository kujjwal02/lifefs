//! The language a window line was heard in (decision 120).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// Which language the engine of a window line heard it in (decision 120).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum HeardAs {
    /// The call's set language, on the call's route. A line written before the field existed
    /// reads as this.
    #[default]
    CallLanguage,
    /// The Mac's spoken-language check found the window not English, so Deepgram heard it in
    /// `multi`. Such a line has its own id, beside the window's `call_language` line.
    NotEnglish,
}

impl ClosedSet for HeardAs {
    const FIELD: &'static str = "heard_as";
}

impl HeardAs {
    /// Whether the line was heard in the call's language. A line so heard leaves the field
    /// out of its JSON, so it keeps the bytes and the id an older build sent.
    #[must_use]
    pub const fn is_call_language(&self) -> bool {
        match self {
            Self::CallLanguage => true,
            Self::NotEnglish => false,
        }
    }
}
