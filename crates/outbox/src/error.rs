use crate::OutboxId;
use crate::entry::InvalidTransition;

#[derive(Debug, thiserror::Error)]
pub enum OutboxError {
    #[error("outbox database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("cannot create the outbox folder: {0}")]
    CreateFolder(#[source] std::io::Error),
    #[error("invalid upload field {field}: {reason}")]
    InvalidUpload { field: &'static str, reason: String },
    #[error("outbox row {0} does not exist")]
    UnknownId(OutboxId),
    #[error(transparent)]
    InvalidTransition(#[from] InvalidTransition),
    #[error("outbox row {id} has an invalid {field} column: {reason}")]
    CorruptRow {
        id: OutboxId,
        field: &'static str,
        reason: String,
    },
    #[error("a stop request has an unreadable requested_at")]
    CorruptStopRequest,
    #[error("the pause of source {source_kind} has an invalid {field} column")]
    CorruptPause {
        source_kind: &'static str,
        field: &'static str,
    },
    #[error("the click request of session {session_id} has an invalid column")]
    CorruptClickRequest { session_id: String },
    #[error("the stored extension hello has an invalid {field} column")]
    CorruptExtensionHello { field: &'static str },
    #[error("a Meet session judgement has an invalid admission column")]
    CorruptJudgement,
    #[error("the reader state of source {source_kind} is not JSON")]
    CorruptReaderState { source_kind: &'static str },
    #[error(transparent)]
    InvalidPause(#[from] lifefs_core::SourcePauseTransitionError),
    #[error("outbox schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },
}
