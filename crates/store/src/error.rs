use std::fmt;

use lifefs_core::call::CallTransitionError;
use lifefs_core::{
    CallId, InvalidPipelineVersion, JobId, JobTransitionError, MeetingId, UnknownVariant,
};

use sqlx::error::ErrorKind;

/// A store failure. Messages name fields and ids, never stored content.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The database refused or failed the statement. The message names the classified cause
    /// only. The sqlx error is not the `source`, because its text carries the Postgres message,
    /// which can quote stored values.
    #[error("the database operation failed: {}", DatabaseCause(.0))]
    Database(sqlx::Error),
    /// The database cannot serve now: no connection, a dropped one, or a server that is shutting
    /// down, recovering or full. Nothing was written; the same call may succeed later.
    #[error("the database cannot be reached: {}", DatabaseCause(.0))]
    Unreachable(sqlx::Error),
    #[error("a database migration failed")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// The lease expired, or another worker or event took the job. The worker must stop and
    /// write nothing more.
    #[error("the job lease is no longer held by this worker")]
    LeaseLost,
    #[error(transparent)]
    Transition(#[from] JobTransitionError),
    #[error("job {0} does not exist")]
    JobNotFound(JobId),
    #[error("meeting {0} does not exist")]
    MeetingNotFound(MeetingId),
    #[error("call {0} does not exist")]
    CallNotFound(CallId),
    /// The call's state does not take the event, such as a Stop on an ended call.
    #[error(transparent)]
    CallTransition(#[from] CallTransitionError),
    /// The call media record's state does not take the event.
    #[error(transparent)]
    CallMediaTransition(#[from] lifefs_core::call_media::CallMediaError),
    /// A stored closed-set value outside the set: the schema and the code disagree.
    #[error("stored value: {0}")]
    StoredVariant(#[from] UnknownVariant),
    #[error("stored value: {0}")]
    StoredPipelineVersion(#[from] InvalidPipelineVersion),
    /// A stored row breaks an invariant the CHECK constraints should hold.
    #[error("stored {field} is invalid")]
    Corrupt { field: &'static str },
    /// A stored call audio line has a `payload.type` this build does not read, as after a roll
    /// back past the change that added it. Nothing is written; a roll forward reads it.
    #[error("stored call-audio line: {0}")]
    UnknownLineType(UnknownVariant),
    /// An argument outside its bounds.
    #[error("{field} is invalid: {reason}")]
    Invalid {
        field: &'static str,
        reason: &'static str,
    },
    #[error("a JSON value could not be encoded or decoded")]
    Json(#[from] serde_json::Error),
    /// The store holds another value for a secret the import offers. The stored one stays.
    #[error("another {kind} secret is already stored; the import does not overwrite it")]
    ImportedSecretConflict { kind: lifefs_settings::SecretKind },
    /// Settings or a secret failed to map, seal or store. Its message holds no secret value.
    #[error(transparent)]
    Settings(#[from] lifefs_settings::SettingsError),
    #[error("{field} is outside the range Postgres stores")]
    TimeRange { field: &'static str },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Every sqlx error enters the store's error type here, so whether the database could serve is
/// decided once, for every caller.
impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        if is_unreachable(&error) {
            Self::Unreachable(error)
        } else {
            Self::Database(error)
        }
    }
}

/// SQLSTATEs that say the server cannot serve this session now, as opposed to refusing the
/// statement: class 08 (connection exception), 57P01 to 57P03 (admin shutdown, crash shutdown,
/// cannot connect now, the codes of a restart or crash recovery), 57P05 (idle session timeout)
/// and 53300 (too many connections). sqlx names no SQLSTATE constants, so the list is here.
fn is_unavailable_state(code: &str) -> bool {
    code.starts_with("08") || matches!(code, "57P01" | "57P02" | "57P03" | "57P05" | "53300")
}

fn is_unreachable(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::PoolTimedOut
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Database(database) => database
            .code()
            .is_some_and(|code| is_unavailable_state(&code)),
        sqlx::Error::Configuration(_)
        | sqlx::Error::InvalidArgument(_)
        | sqlx::Error::Protocol(_)
        | sqlx::Error::RowNotFound
        | sqlx::Error::TypeNotFound { .. }
        | sqlx::Error::ColumnIndexOutOfBounds { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Encode(_)
        | sqlx::Error::Decode(_)
        | sqlx::Error::AnyDriverError(_)
        | sqlx::Error::Migrate(_)
        | sqlx::Error::InvalidSavePointStatement
        | sqlx::Error::BeginFailed
        // sqlx::Error is non_exhaustive; a kind added upstream counts as a refused statement.
        | _ => false,
    }
}

/// The parts of a sqlx error that hold no stored content: its kind, the io error kind, the
/// SQLSTATE code, and the constraint and table names. Never the Postgres message or DETAIL.
struct DatabaseCause<'a>(&'a sqlx::Error);

impl fmt::Display for DatabaseCause<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            sqlx::Error::Database(database) => write_database_cause(f, database.as_ref()),
            sqlx::Error::Io(io) => write!(f, "io error {:?}", io.kind()),
            sqlx::Error::Configuration(_) => f.write_str("invalid connection configuration"),
            sqlx::Error::InvalidArgument(_) => f.write_str("invalid argument"),
            sqlx::Error::Tls(_) => f.write_str("TLS handshake failed"),
            sqlx::Error::Protocol(_) => f.write_str("protocol error"),
            sqlx::Error::RowNotFound => f.write_str("no row found"),
            sqlx::Error::TypeNotFound { type_name } => write!(f, "type {type_name} not found"),
            sqlx::Error::ColumnIndexOutOfBounds { index, len } => {
                write!(f, "column index {index} out of bounds for {len} columns")
            }
            sqlx::Error::ColumnNotFound(column) => write!(f, "column {column} not found"),
            sqlx::Error::ColumnDecode { index, .. } => write!(f, "column {index} did not decode"),
            sqlx::Error::Encode(_) => f.write_str("a value did not encode"),
            sqlx::Error::Decode(_) => f.write_str("a value did not decode"),
            sqlx::Error::PoolTimedOut => f.write_str("no connection free before the timeout"),
            sqlx::Error::PoolClosed => f.write_str("the connection pool is closed"),
            sqlx::Error::WorkerCrashed => f.write_str("the connection worker crashed"),
            sqlx::Error::Migrate(_) => f.write_str("migration error"),
            sqlx::Error::InvalidSavePointStatement | sqlx::Error::BeginFailed => {
                f.write_str("transaction did not begin")
            }
            sqlx::Error::AnyDriverError(_) => f.write_str("Any driver error"),
            // sqlx::Error is non_exhaustive; a variant added upstream prints as unclassified.
            _ => f.write_str("unclassified sqlx error"),
        }
    }
}

fn write_database_cause(
    f: &mut fmt::Formatter<'_>,
    database: &dyn sqlx::error::DatabaseError,
) -> fmt::Result {
    let kind = match database.kind() {
        ErrorKind::UniqueViolation => "unique violation",
        ErrorKind::ForeignKeyViolation => "foreign key violation",
        ErrorKind::NotNullViolation => "not-null violation",
        ErrorKind::CheckViolation => "check violation",
        ErrorKind::ExclusionViolation => "exclusion violation",
        // ErrorKind is non_exhaustive; a kind added upstream prints as the SQLSTATE alone.
        ErrorKind::Other | _ => "database error",
    };
    f.write_str(kind)?;
    if let Some(code) = database.code() {
        write!(f, ", SQLSTATE {code}")?;
    }
    if let Some(constraint) = database.constraint() {
        write!(f, ", constraint {constraint}")?;
    }
    if let Some(table) = database.table() {
        write!(f, ", table {table}")?;
    }
    Ok(())
}
