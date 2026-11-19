//! `lifefs-source-sdk` storage: source connections with their state and cursor, observation
//! writes for the pull runner, and the read a matcher runs over one source's streams.

use std::str::FromStr as _;

use jiff::Timestamp;
use lifefs_core::{ClosedSet, ObservationId, SourceConnection, SourceKind};
use lifefs_source_sdk::{
    ConnectionKey, ObservationOutcome, SourceObservation, SourceRepository, StoredConnection,
};

use crate::{Error, NewObservation, ObservationWrite, Result, Store, clock};

/// The most rows [`Store::stream_histories`] returns.
const MAX_HISTORY_ROWS: i64 = 5_000;

/// One stored observation as a reader of its source sees it.
#[derive(Debug, Clone)]
pub struct StoredObservation {
    pub id: ObservationId,
    pub external_id: String,
    pub stream_key: String,
    pub observed_at: Timestamp,
    pub body: serde_json::Value,
}

impl SourceRepository for Store {
    type Error = Error;

    async fn connection(&self, key: &ConnectionKey) -> Result<Option<StoredConnection>> {
        let row = sqlx::query!(
            "SELECT state, cursor, last_attempt_at, last_success_at FROM source_connections
             WHERE source_kind = $1 AND account = $2",
            key.kind.as_str(),
            key.account,
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(StoredConnection {
                state: serde_json::from_value(row.state)?,
                cursor: row.cursor,
                last_attempt_at: optional_time(row.last_attempt_at, "last_attempt_at")?,
                last_success_at: optional_time(row.last_success_at, "last_success_at")?,
            })
        })
        .transpose()
    }

    async fn put_connection(
        &self,
        key: &ConnectionKey,
        connection: &StoredConnection,
    ) -> Result<()> {
        let state = serde_json::to_value(connection.state)?;
        let last_attempt_at = connection
            .last_attempt_at
            .map(|at| clock::to_db(at, "last_attempt_at"))
            .transpose()?;
        let last_success_at = connection
            .last_success_at
            .map(|at| clock::to_db(at, "last_success_at"))
            .transpose()?;
        sqlx::query!(
            "INSERT INTO source_connections
                 (source_kind, account, state, cursor, last_attempt_at, last_success_at)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (source_kind, account) DO UPDATE
                 SET state = excluded.state,
                     cursor = excluded.cursor,
                     last_attempt_at = excluded.last_attempt_at,
                     last_success_at = excluded.last_success_at, updated_at = now()",
            key.kind.as_str(),
            key.account,
            state,
            connection.cursor,
            last_attempt_at,
            last_success_at,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn set_state(&self, key: &ConnectionKey, state: SourceConnection) -> Result<()> {
        let state = serde_json::to_value(state)?;
        sqlx::query!(
            "INSERT INTO source_connections (source_kind, account, state) VALUES ($1, $2, $3)
             ON CONFLICT (source_kind, account) DO UPDATE
                 SET state = excluded.state, updated_at = now()",
            key.kind.as_str(),
            key.account,
            state,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn connections(&self) -> Result<Vec<(ConnectionKey, StoredConnection)>> {
        let rows = sqlx::query!(
            "SELECT source_kind, account, state, cursor, last_attempt_at, last_success_at
             FROM source_connections ORDER BY source_kind, account"
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let key = ConnectionKey {
                    kind: SourceKind::from_str(&row.source_kind)?,
                    account: row.account,
                };
                let state: SourceConnection = serde_json::from_value(row.state)?;
                let connection = StoredConnection {
                    state,
                    cursor: row.cursor,
                    last_attempt_at: optional_time(row.last_attempt_at, "last_attempt_at")?,
                    last_success_at: optional_time(row.last_success_at, "last_success_at")?,
                };
                Ok((key, connection))
            })
            .collect()
    }

    async fn put_observation(
        &self,
        kind: SourceKind,
        observation: &SourceObservation,
    ) -> Result<ObservationOutcome> {
        let new = NewObservation {
            source_kind: kind,
            external_id: observation.external_id().to_owned(),
            stream_key: observation.stream_key().to_owned(),
            observed_at: observation.observed_at(),
            raw: observation.raw().to_vec(),
        };
        Ok(match Store::put_observation(self, &new).await? {
            ObservationWrite::Inserted(_) => ObservationOutcome::Inserted,
            ObservationWrite::Unchanged(_) => ObservationOutcome::Unchanged,
            ObservationWrite::Conflict(_) => ObservationOutcome::Conflict,
        })
    }
}

impl Store {
    /// Every observation of `kind` whose stream has at least one observation in
    /// `observed_from..=observed_to`, oldest first, at most 5,000. A matcher picks each stream's
    /// latest version from these, so a version that moved out of the window still wins.
    ///
    /// # Errors
    /// [`Error::Database`] when the read fails.
    pub async fn stream_histories(
        &self,
        kind: SourceKind,
        observed_from: Timestamp,
        observed_to: Timestamp,
    ) -> Result<Vec<StoredObservation>> {
        let from = clock::to_db(observed_from, "observed_from")?;
        let to = clock::to_db(observed_to, "observed_to")?;
        let rows = sqlx::query!(
            "SELECT id, external_id, stream_key, observed_at, body FROM observations
             WHERE source_id = $1 AND stream_key IN (
                 SELECT stream_key FROM observations
                 WHERE source_id = $1 AND observed_at BETWEEN $2 AND $3)
             ORDER BY observed_at, id
             LIMIT $4",
            kind.as_str(),
            from,
            to,
            MAX_HISTORY_ROWS,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredObservation {
                    id: ObservationId::from_uuid(row.id),
                    external_id: row.external_id,
                    stream_key: row.stream_key,
                    observed_at: clock::from_db(row.observed_at, "observed_at")?,
                    body: row.body,
                })
            })
            .collect()
    }
}

fn optional_time(
    at: Option<time::OffsetDateTime>,
    field: &'static str,
) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}
