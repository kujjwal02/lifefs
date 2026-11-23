use lifefs_core::legacy::LegacyMeetingId;

/// What an mc import batch can fail with: a store error, a record that names an mc meeting the
/// import did not write first, or a calendar match whose snapshot observation is not stored. Only the import knows mc row ids, so the store has no variant
/// for the second case.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Store(#[from] lifefs_store::Error),
    #[error("mc meeting {} was not imported", .0.as_i64())]
    LegacyMeetingNotFound(LegacyMeetingId),
    #[error(
        "the calendar match of mc meeting {} has no stored event snapshot, so its invitees are unknown",
        .0.as_i64()
    )]
    CalendarSnapshotNotFound(LegacyMeetingId),
}

impl From<sqlx::Error> for ImportError {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(lifefs_store::Error::from(error))
    }
}

pub type ImportResult<T> = std::result::Result<T, ImportError>;
