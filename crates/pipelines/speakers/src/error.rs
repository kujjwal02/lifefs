//! The one error of the speakers pipeline.

use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum SpeakersError {
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("call {call_id} has no diarization")]
    NoDiarization { call_id: Uuid },
    #[error("call {call_id} has no speaker {speaker}")]
    UnknownSpeaker { call_id: Uuid, speaker: u8 },
    #[error("person {person_id} does not exist")]
    UnknownPerson { person_id: Uuid },
    #[error("call {call_id} speaker {speaker} has no voice vector")]
    NoVoiceForSpeaker { call_id: Uuid, speaker: u8 },
    #[error("voice vector has {dims} numbers, expected 512")]
    WrongVectorLength { dims: usize },
    #[error("field {field}: {reason}")]
    Invalid {
        field: &'static str,
        reason: &'static str,
    },
    #[error("stored value: {0}")]
    Stored(String),
    #[error("agent run failed")]
    AgentFailed,
    /// The naming line the owner's panel showed is no longer the call's (decision 98): the
    /// panel must read the speakers again before a confirmation.
    #[error("call {call_id} numbers its speakers by another line now")]
    NamingLineChanged { call_id: Uuid },
}

impl SpeakersError {
    /// The error's closed kind for a log's `error.kind`. It names no id, name or vector.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Database(_) => "store_failed",
            Self::AgentFailed => "agent_failed",
            Self::Invalid { .. } => "invalid_reply",
            Self::NamingLineChanged { .. } => "naming_line_changed",
            Self::NoDiarization { .. }
            | Self::UnknownSpeaker { .. }
            | Self::UnknownPerson { .. }
            | Self::NoVoiceForSpeaker { .. }
            | Self::WrongVectorLength { .. }
            | Self::Stored(_) => "stored_speakers_unreadable",
        }
    }
}

/// A store read keeps its database cause; every other store error is a stored value this crate
/// cannot use. Store error texts name fields and ids, never a vector or a name.
impl From<lifefs_store::Error> for SpeakersError {
    fn from(error: lifefs_store::Error) -> Self {
        match error {
            lifefs_store::Error::Database(cause) | lifefs_store::Error::Unreachable(cause) => {
                Self::Database(cause)
            }
            other @ (lifefs_store::Error::Migrate(_)
            | lifefs_store::Error::LeaseLost
            | lifefs_store::Error::Transition(_)
            | lifefs_store::Error::JobNotFound(_)
            | lifefs_store::Error::MeetingNotFound(_)
            | lifefs_store::Error::CallNotFound(_)
            | lifefs_store::Error::CallTransition(_)
            | lifefs_store::Error::CallMediaTransition(_)
            | lifefs_store::Error::StoredVariant(_)
            | lifefs_store::Error::StoredPipelineVersion(_)
            | lifefs_store::Error::Corrupt { .. }
            | lifefs_store::Error::UnknownLineType(_)
            | lifefs_store::Error::Invalid { .. }
            | lifefs_store::Error::Json(_)
            | lifefs_store::Error::ImportedSecretConflict { .. }
            | lifefs_store::Error::Settings(_)
            | lifefs_store::Error::TimeRange { .. }) => Self::Stored(other.to_string()),
        }
    }
}
