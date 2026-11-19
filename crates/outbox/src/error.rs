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
    #[error("source switch {id} has an invalid {field} column")]
    CorruptSwitch { id: i64, field: &'static str },
    #[error("outbox schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },
}
