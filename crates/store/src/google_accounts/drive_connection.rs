//! Each Google account's Drive sign-in state (decision 77), apart from its calendar connection,
//! so a revoked Drive grant marks only Drive. The state is core's [`SourceConnection`], and every
//! change goes through `lifefs_core::connection::step`, as `lifefs_source_sdk::moved` applies it.
//! Like the source connections, it keeps no transition rows; the server logs each move.

use lifefs_core::connection::step;
use lifefs_core::{AuthProblem, SourceConnection, SourceConnectionEvent};
use lifefs_source_sdk::{event_at, moved};
use sqlx::PgConnection;

use crate::{Result, Store};

/// What one Drive event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriveConnectionWrite {
    pub before: SourceConnection,
    pub after: SourceConnection,
}

/// [`Store::google_drive_connections`] on a connection the caller holds, for one transaction over
/// many tables.
pub(crate) async fn google_drive_connections_in(
    connection: &mut sqlx::PgConnection,
) -> Result<Vec<(String, SourceConnection)>> {
    let rows = sqlx::query!("SELECT email, state FROM google_drive_connections")
        .fetch_all(connection)
        .await?;
    rows.into_iter()
        .map(|row| Ok((row.email, serde_json::from_value(row.state)?)))
        .collect()
}

impl Store {
    /// Every account's Drive connection. An account with no row has had no Drive token request.
    ///
    /// # Errors
    /// [`crate::Error::Json`] for a stored state that does not parse, or [`crate::Error::Database`].
    pub async fn google_drive_connections(&self) -> Result<Vec<(String, SourceConnection)>> {
        let mut connection = self.pool.acquire().await?;
        google_drive_connections_in(&mut connection).await
    }

    /// The Drive connection of `email`. `None` when no Drive token was asked for it yet.
    ///
    /// # Errors
    /// [`crate::Error::Json`] for a stored state that does not parse, or [`crate::Error::Database`].
    pub async fn google_drive_connection(&self, email: &str) -> Result<Option<SourceConnection>> {
        let stored = sqlx::query_scalar!(
            "SELECT state FROM google_drive_connections WHERE lower(email) = lower($1)",
            email,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(stored.map(serde_json::from_value).transpose()?)
    }

    /// Applies `event` to the Drive connection of `email`. A first event starts from "not signed
    /// in". An event that start does not take, such as a network fault, says nothing about the
    /// grant, so nothing is written and the reply is `None`. An event a stored state does not
    /// take, such as a check result while paused, leaves it as it is. An address with no account
    /// writes nothing and replies `None`.
    ///
    /// # Errors
    /// [`crate::Error::Json`] for a stored state that does not parse, or [`crate::Error::Database`].
    pub async fn apply_google_drive_event(
        &self,
        email: &str,
        event: &SourceConnectionEvent,
    ) -> Result<Option<DriveConnectionWrite>> {
        let mut transaction = self.pool.begin().await?;
        let written = apply_drive_event_in(&mut transaction, email, event).await?;
        transaction.commit().await?;
        Ok(written)
    }
}

/// [`Store::apply_google_drive_event`] inside the caller's transaction. `email` matches in any
/// case.
pub(super) async fn apply_drive_event_in(
    connection: &mut PgConnection,
    email: &str,
    event: &SourceConnectionEvent,
) -> Result<Option<DriveConnectionWrite>> {
    let stored = sqlx::query_scalar!(
        "SELECT state FROM google_drive_connections WHERE lower(email) = lower($1) FOR UPDATE",
        email,
    )
    .fetch_optional(&mut *connection)
    .await?;
    let before = if let Some(state) = stored {
        serde_json::from_value(state)?
    } else {
        let start = SourceConnection::NeedsAuth {
            problem: AuthProblem::NotSignedIn,
            since: event_at(event),
        };
        if step(&start, event).is_err() {
            return Ok(None);
        }
        start
    };
    let after = moved(before, event);
    let written = sqlx::query!(
        "INSERT INTO google_drive_connections (email, state)
         SELECT email, $2 FROM google_accounts WHERE lower(email) = lower($1)
         ON CONFLICT (email) DO UPDATE SET state = EXCLUDED.state, updated_at = now()",
        email,
        serde_json::to_value(after)?,
    )
    .execute(&mut *connection)
    .await?;
    Ok((written.rows_affected() == 1).then_some(DriveConnectionWrite { before, after }))
}
