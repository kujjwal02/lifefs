use std::fmt;

use lifefs_core::legacy::LegacyMeetingId;

/// What an mc import batch can fail with: a store error, or a record that names an mc meeting
/// the import did not write first. Only the import knows mc row ids, so the store has no variant
/// for the second case. Written by hand: `thiserror` would add a dependency edge to the generated
/// library table for one small enum.
#[derive(Debug)]
pub enum ImportError {
    Store(lifefs_store::Error),
    LegacyMeetingNotFound(LegacyMeetingId),
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(formatter),
            Self::LegacyMeetingNotFound(id) => {
                write!(formatter, "mc meeting {} was not imported", id.as_i64())
            }
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::LegacyMeetingNotFound(_) => None,
        }
    }
}

impl From<lifefs_store::Error> for ImportError {
    fn from(error: lifefs_store::Error) -> Self {
        Self::Store(error)
    }
}

impl From<sqlx::Error> for ImportError {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(lifefs_store::Error::from(error))
    }
}

pub type ImportResult<T> = std::result::Result<T, ImportError>;
