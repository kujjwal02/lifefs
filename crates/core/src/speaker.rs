//! Who spoke when in a call, and how sure lifefs is of each speaker's name.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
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
/// of two models are never compared. `vector` holds [`VOICE_EMBEDDING_DIMS`] finite numbers
/// with a non-zero norm: a body that breaks this fails to deserialize, with the rule it broke.
/// `Debug` prints the vector's length only: a voice vector identifies a person.
#[derive(Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceEmbedding {
    pub speaker: u8,
    pub model: String,
    #[serde(deserialize_with = "checked_vector")]
    pub vector: Vec<f32>,
}

/// Below this length a vector has no direction, and its cosine distance to any vector is NaN.
const MIN_VOICE_NORM: f64 = f64::EPSILON;

/// A voice vector that breaks the [`VoiceEmbedding`] rule. Holds no number of the vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum VoiceEmbeddingError {
    #[error("voice.vector has {found} numbers; it must have {VOICE_EMBEDDING_DIMS}")]
    WrongLength { found: usize },
    #[error("voice.vector holds a number that is not finite")]
    NotFinite,
    #[error("voice.vector is a zero vector")]
    ZeroNorm,
}

fn checked_vector<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<f32>, D::Error> {
    let vector = Vec::<f32>::deserialize(deserializer)?;
    check_vector(&vector).map_err(serde::de::Error::custom)?;
    Ok(vector)
}

fn check_vector(vector: &[f32]) -> Result<(), VoiceEmbeddingError> {
    if vector.len() != VOICE_EMBEDDING_DIMS {
        return Err(VoiceEmbeddingError::WrongLength {
            found: vector.len(),
        });
    }
    if vector.iter().any(|number| !number.is_finite()) {
        return Err(VoiceEmbeddingError::NotFinite);
    }
    let norm = vector
        .iter()
        .map(|number| f64::from(*number).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm <= MIN_VOICE_NORM {
        return Err(VoiceEmbeddingError::ZeroNorm);
    }
    Ok(())
}

/// Hand-written so a `?voice` in a log never prints the vector: `Debug` is all this needs, and
/// a redaction derive crate would add a dependency for one struct.
impl std::fmt::Debug for VoiceEmbedding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VoiceEmbedding")
            .field("speaker", &self.speaker)
            .field("model", &self.model)
            .field("vector_len", &self.vector.len())
            .finish()
    }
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

/// What can happen to a speaker's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeakerIdentityEvent {
    /// A stored voice is near the speaker's voice.
    VoiceSuggested,
    /// The transcript gave a name for the speaker.
    NameSuggested,
    /// lifefs has no proposal for the speaker any more.
    MatchWithdrawn,
    /// The owner set or accepted the person.
    OwnerConfirmed,
    /// The owner said the speaker is nobody they want named.
    OwnerMarkedUnknown,
    /// The owner deleted the person tied to the speaker.
    PersonDeleted,
    /// Another speaker of the call, with identity `merged`, was merged into this one.
    Merged { merged: SpeakerIdentity },
}

/// A move [`speaker_identity_step`] refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpeakerIdentityError {
    /// The owner answered for this speaker, and lifefs never replaces the owner's answer.
    #[error("the owner decided this speaker ({current}); a machine event cannot change it")]
    OwnerDecided { current: SpeakerIdentity },
    /// A person delete reached a speaker that names no person.
    #[error("speaker {current} names no person, so a person delete cannot release it")]
    NoPerson { current: SpeakerIdentity },
}

/// The one rule for every change of a speaker's identity.
///
/// The owner's latest answer always wins, and a deleted person leaves every speaker tied to them
/// unassigned. A machine event moves a speaker only while the owner
/// has not answered. A merge carries the merged speaker's confirmed person to a kept speaker
/// the owner has not answered for; every other merge keeps the identity.
///
/// # Errors
/// [`SpeakerIdentityError::OwnerDecided`] for a machine event on a speaker the owner decided,
/// [`SpeakerIdentityError::NoPerson`] for a person delete on a speaker with no person.
pub const fn speaker_identity_step(
    current: SpeakerIdentity,
    event: SpeakerIdentityEvent,
) -> Result<SpeakerIdentity, SpeakerIdentityError> {
    let owner_decided = match current {
        SpeakerIdentity::Confirmed | SpeakerIdentity::MarkedUnknown => true,
        SpeakerIdentity::Unassigned | SpeakerIdentity::Suggested => false,
    };
    let machine_target = match event {
        SpeakerIdentityEvent::OwnerConfirmed => return Ok(SpeakerIdentity::Confirmed),
        SpeakerIdentityEvent::OwnerMarkedUnknown => return Ok(SpeakerIdentity::MarkedUnknown),
        SpeakerIdentityEvent::PersonDeleted => {
            return match current {
                SpeakerIdentity::Suggested | SpeakerIdentity::Confirmed => {
                    Ok(SpeakerIdentity::Unassigned)
                }
                SpeakerIdentity::Unassigned | SpeakerIdentity::MarkedUnknown => {
                    Err(SpeakerIdentityError::NoPerson { current })
                }
            };
        }
        SpeakerIdentityEvent::Merged { merged } => {
            return match merged {
                SpeakerIdentity::Confirmed if !owner_decided => Ok(SpeakerIdentity::Confirmed),
                SpeakerIdentity::Confirmed
                | SpeakerIdentity::Unassigned
                | SpeakerIdentity::Suggested
                | SpeakerIdentity::MarkedUnknown => Ok(current),
            };
        }
        SpeakerIdentityEvent::VoiceSuggested | SpeakerIdentityEvent::NameSuggested => {
            SpeakerIdentity::Suggested
        }
        SpeakerIdentityEvent::MatchWithdrawn => SpeakerIdentity::Unassigned,
    };
    if owner_decided {
        Err(SpeakerIdentityError::OwnerDecided { current })
    } else {
        Ok(machine_target)
    }
}
