//! The reader state a desktop source resumes from after an app restart (E6), kept as the
//! `cursor` of its `source_connections` row, and observation counts per source for the e2e
//! driver.

use jiff::Timestamp;
use lifefs_core::{ClosedSet, SourceConnection, SourceKind};

use crate::{Error, Result, Store, clock};

/// Desktop sources have one connection each, so their account is empty.
const SINGLE_ACCOUNT: &str = "";

/// Observations of one source whose streams began at or after a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservationStats {
    pub count: u64,
    /// The sum over those streams of each stream's highest seq (the number after the last `:`
    /// of `external_id`). Equal to `count` when no stream has a gap, since seq starts at 1.
    pub last_seq: u64,
}

impl Store {
    /// Replaces a source's reader state. A source with no connection row gets one in
    /// `Healthy`, as the source SDK starts a connection it sees first.
    ///
    /// # Errors
    /// [`Error::Invalid`] for a value that is not a JSON object, [`Error::Database`].
    pub async fn put_reader_state(
        &self,
        source: SourceKind,
        reader_state: &serde_json::Value,
    ) -> Result<()> {
        if !reader_state.is_object() {
            return Err(Error::Invalid {
                field: "reader_state",
                reason: "not a JSON object",
            });
        }
        let mut connection = self.pool.acquire().await?;
        let now = clock::now(&mut connection).await?;
        sqlx::query!(
            "INSERT INTO source_connections (source_kind, account, state, cursor)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (source_kind, account)
               DO UPDATE SET cursor = excluded.cursor, updated_at = now()",
            source.as_str(),
            SINGLE_ACCOUNT,
            serde_json::to_value(SourceConnection::Healthy { since: now })?,
            reader_state,
        )
        .execute(&mut *connection)
        .await?;
        Ok(())
    }

    /// The reader state a source stored last, if any.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn reader_state(&self, source: SourceKind) -> Result<Option<serde_json::Value>> {
        let cursor = sqlx::query_scalar!(
            "SELECT cursor FROM source_connections WHERE source_kind = $1 AND account = $2",
            source.as_str(),
            SINGLE_ACCOUNT,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(cursor.flatten())
    }

    /// Counts the observations of `source` in streams whose first observation is at or after
    /// `since`, so a stream is counted whole or not at all.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn observation_stats(
        &self,
        source: SourceKind,
        since: Timestamp,
    ) -> Result<ObservationStats> {
        let row = sqlx::query!(
            r#"WITH streams AS (
                 SELECT count(*) AS line_count,
                        max(substring(external_id FROM ':([0-9]+)$')::bigint) AS last_seq
                 FROM observations WHERE source_id = $1
                 GROUP BY stream_key HAVING min(observed_at) >= $2)
               SELECT COALESCE(sum(line_count), 0)::bigint AS "count!",
                      COALESCE(sum(last_seq), 0)::bigint AS "last_seq!"
               FROM streams"#,
            source.as_str(),
            clock::to_db(since, "since")?,
        )
        .fetch_one(&self.pool)
        .await?;
        let count = u64::try_from(row.count).map_err(|_| Error::Corrupt { field: "count" })?;
        let last_seq =
            u64::try_from(row.last_seq).map_err(|_| Error::Corrupt { field: "last_seq" })?;
        Ok(ObservationStats { count, last_seq })
    }
}
