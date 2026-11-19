//! Who spoke when in a call, and how sure lifefs is of each speaker's name.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// The length of a [`VoiceEmbedding`] vector.
pub const VOICE_EMBEDDING_DIMS: usize = 512;

/// One stretch of speech by one speaker. `speaker` is the number the separation gave within
/// this call. The times count milliseconds from the capture's first sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerTurn {
    pub speaker: u8,
    pub start_ms: u32,
    pub end_ms: u32,
}

/// The voice vector of one speaker of a call. `model` names the embedding model, so vectors
/// of two models are never compared. `vector` holds [`VOICE_EMBEDDING_DIMS`] numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceEmbedding {
    pub speaker: u8,
    pub model: String,
    pub vector: Vec<f32>,
}

/// How a call's speaker is tied to a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SpeakerIdentity {
    /// No person is tied to the speaker.
    Unassigned,
    /// lifefs proposes a person. The owner has not answered.
    Suggested,
    /// A stored voice matched closely enough that lifefs set the person.
    AutoLabelled,
    /// The owner set or accepted the person.
    Confirmed,
    /// The owner said the speaker is nobody they want named.
    MarkedUnknown,
}

impl ClosedSet for SpeakerIdentity {
    const FIELD: &'static str = "speaker_identity";
}

/// The engine that splits a stem into speakers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum Separation {
    Pyannote,
}

impl ClosedSet for Separation {
    const FIELD: &'static str = "separation";
}
