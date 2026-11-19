//! `lifefs-source-sdk` storage: source connections with their state and cursor, observation
//! writes for the pull runner, and the read a matcher runs over one source's streams.

use std::str::FromStr as _;

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet as _, ObservationId, SourceConnection, SourceConnectionEvent, SourceKind,
};
use lifefs_source_sdk::{
    ConnectionKey, CursorChange, ObservationOutcome, PullRecord, SourceObservation,
    SourceRepository, StoredConnection, event_at, moved,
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

    async fn apply_event(
        &self,
        key: &ConnectionKey,
        event: &SourceConnectionEvent,
    ) -> Result<SourceConnection> {
        let mut transaction = self.pool.begin().await?;
        let current = lock_state(&mut transaction, key, event_at(event)).await?;
        let next = moved(current, event);
        record_switch(&mut transaction, key, event).await?;
        let state = serde_json::to_value(next)?;
        sqlx::query!(
            "UPDATE source_connections SET state = $3, updated_at = now()
             WHERE source_kind = $1 AND account = $2",
            key.kind.as_str(),
            key.account,
            state,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(next)
    }

    async fn record_pull(
        &self,
        key: &ConnectionKey,
        pull: &PullRecord,
    ) -> Result<SourceConnection> {
        let last_attempt_at = pull
            .last_attempt_at
            .map(|at| clock::to_db(at, "last_attempt_at"))
            .transpose()?;
        let last_success_at = pull
            .last_success_at
            .map(|at| clock::to_db(at, "last_success_at"))
            .transpose()?;
        let (is_cursor_written, cursor) = match &pull.cursor {
            CursorChange::Keep => (false, None),
            CursorChange::Set(cursor) => (true, Some(cursor)),
            CursorChange::Clear => (true, None),
        };
        let mut transaction = self.pool.begin().await?;
        let current = lock_state(&mut transaction, key, pull.at).await?;
        let next = pull
            .event
            .as_ref()
            .map_or(current, |event| moved(current, event));
        let state = serde_json::to_value(next)?;
        sqlx::query!(
            "UPDATE source_connections
             SET state = $3,
                 cursor = CASE WHEN $4 THEN $5 ELSE cursor END,
                 last_attempt_at = $6,
                 last_success_at = COALESCE($7, last_success_at),
                 updated_at = now()
             WHERE source_kind = $1 AND account = $2",
            key.kind.as_str(),
            key.account,
            state,
            is_cursor_written,
            cursor,
            last_attempt_at,
            last_success_at,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(next)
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

/// Appends the user's pause or resume to the switch log, in the transaction that moves the
/// connection, so the log and the state never disagree. Other events are not switches.
async fn record_switch(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    key: &ConnectionKey,
    event: &SourceConnectionEvent,
) -> Result<()> {
    let (switched_to, at) = match event {
        SourceConnectionEvent::PauseRequested { at } => ("paused", *at),
        SourceConnectionEvent::ResumeRequested { at } => ("recording", *at),
        SourceConnectionEvent::Authorized { .. }
        | SourceConnectionEvent::AuthLost { .. }
        | SourceConnectionEvent::CheckPassed { .. }
        | SourceConnectionEvent::CheckFailed { .. } => return Ok(()),
    };
    sqlx::query!(
        "INSERT INTO source_switches (source_kind, account, switched_to, at)
         VALUES ($1, $2, $3, $4)",
        key.kind.as_str(),
        key.account,
        switched_to,
        clock::to_db(at, "at")?,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

impl Store {
    /// Whether the user had paused `source` at `at`: its newest switch at or before `at` is a
    /// pause. A source with no switch was never paused.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn was_source_paused_at(&self, source: SourceKind, at: Timestamp) -> Result<bool> {
        let newest = sqlx::query_scalar!(
            "SELECT switched_to FROM source_switches
             WHERE source_kind = $1 AND at <= $2
             ORDER BY at DESC, id DESC LIMIT 1",
            source.as_str(),
            clock::to_db(at, "at")?,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(newest.as_deref() == Some("paused"))
    }
}

/// Adds the connection, healthy from `at`, when it is new, then locks its row and returns the
/// state. The lock holds until the transaction ends, so the next step reads the newest state.
async fn lock_state(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    key: &ConnectionKey,
    at: Timestamp,
) -> Result<SourceConnection> {
    let initial = serde_json::to_value(StoredConnection::new(at).state)?;
    sqlx::query!(
        "INSERT INTO source_connections (source_kind, account, state) VALUES ($1, $2, $3)
         ON CONFLICT (source_kind, account) DO NOTHING",
        key.kind.as_str(),
        key.account,
        initial,
    )
    .execute(&mut **transaction)
    .await?;
    let row = sqlx::query!(
        "SELECT state FROM source_connections WHERE source_kind = $1 AND account = $2 FOR UPDATE",
        key.kind.as_str(),
        key.account,
    )
    .fetch_one(&mut **transaction)
    .await?;
    Ok(serde_json::from_value(row.state)?)
}

fn optional_time(
    at: Option<time::OffsetDateTime>,
    field: &'static str,
) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}
