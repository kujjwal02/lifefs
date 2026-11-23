//! sqlx stores `time::OffsetDateTime`; the rest of lifefs uses `jiff::Timestamp`. Both sides
//! convert here, through nanoseconds since the Unix epoch.

use jiff::Timestamp;
use sqlx::PgConnection;
use time::OffsetDateTime;

use crate::{Error, Result};

pub(crate) fn to_db(at: Timestamp, field: &'static str) -> Result<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(at.as_nanosecond())
        .map_err(|_| Error::TimeRange { field })
}

pub(crate) fn from_db(at: OffsetDateTime, field: &'static str) -> Result<Timestamp> {
    Timestamp::from_nanosecond(at.unix_timestamp_nanos()).map_err(|_| Error::TimeRange { field })
}

/// The transaction's start time from the database clock, so workers on two hosts agree.
pub(crate) async fn now(connection: &mut PgConnection) -> Result<Timestamp> {
    let at = sqlx::query_scalar!(r#"SELECT now() AS "now!""#)
        .fetch_one(connection)
        .await?;
    from_db(at, "now")
}

/// The database clock's time now, not the transaction's start: a write that waited for a lock
/// stamps the moment it acts.
pub(crate) async fn now_after_wait(connection: &mut PgConnection) -> Result<Timestamp> {
    let at = sqlx::query_scalar!(r#"SELECT clock_timestamp() AS "now!""#)
        .fetch_one(connection)
        .await?;
    from_db(at, "now")
}
