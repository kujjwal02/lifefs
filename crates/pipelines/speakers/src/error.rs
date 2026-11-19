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
}
