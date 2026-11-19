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

/// What can happen to a speaker's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeakerIdentityEvent {
    /// A stored voice is near the speaker's voice.
    VoiceSuggested,
    /// The transcript gave a name for the speaker.
    NameSuggested,
    /// A stored voice is near enough to set the person.
    AutoLabelled,
    /// lifefs has no proposal for the speaker any more.
    MatchWithdrawn,
    /// The owner set or accepted the person.
    OwnerConfirmed,
    /// The owner said the speaker is nobody they want named.
    OwnerMarkedUnknown,
    /// Another speaker of the call, with identity `merged`, was merged into this one.
    Merged { merged: SpeakerIdentity },
}

/// A move [`speaker_identity_step`] refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SpeakerIdentityError {
    /// The owner answered for this speaker, and lifefs never replaces the owner's answer.
    #[error("the owner decided this speaker ({current}); a machine event cannot change it")]
    OwnerDecided { current: SpeakerIdentity },
}

/// The one rule for every change of a speaker's identity.
///
/// The owner's latest answer always wins. A machine event moves a speaker only while the owner
/// has not answered. A merge carries the merged speaker's confirmed person to a kept speaker
/// the owner has not answered for; every other merge keeps the identity.
///
/// # Errors
/// [`SpeakerIdentityError::OwnerDecided`] for a machine event on a speaker the owner decided.
pub const fn speaker_identity_step(
    current: SpeakerIdentity,
    event: SpeakerIdentityEvent,
) -> Result<SpeakerIdentity, SpeakerIdentityError> {
    let owner_decided = match current {
        SpeakerIdentity::Confirmed | SpeakerIdentity::MarkedUnknown => true,
        SpeakerIdentity::Unassigned | SpeakerIdentity::Suggested | SpeakerIdentity::AutoLabelled => {
            false
        }
    };
    let machine_target = match event {
        SpeakerIdentityEvent::OwnerConfirmed => return Ok(SpeakerIdentity::Confirmed),
        SpeakerIdentityEvent::OwnerMarkedUnknown => return Ok(SpeakerIdentity::MarkedUnknown),
        SpeakerIdentityEvent::Merged { merged } => {
            return match merged {
                SpeakerIdentity::Confirmed if !owner_decided => Ok(SpeakerIdentity::Confirmed),
                SpeakerIdentity::Confirmed
                | SpeakerIdentity::Unassigned
                | SpeakerIdentity::Suggested
                | SpeakerIdentity::AutoLabelled
                | SpeakerIdentity::MarkedUnknown => Ok(current),
            };
        }
        SpeakerIdentityEvent::VoiceSuggested | SpeakerIdentityEvent::NameSuggested => {
            SpeakerIdentity::Suggested
        }
        SpeakerIdentityEvent::AutoLabelled => SpeakerIdentity::AutoLabelled,
        SpeakerIdentityEvent::MatchWithdrawn => SpeakerIdentity::Unassigned,
    };
    if owner_decided {
        Err(SpeakerIdentityError::OwnerDecided { current })
    } else {
        Ok(machine_target)
    }
}
