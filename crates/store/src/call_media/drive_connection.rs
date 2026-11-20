//! Google Drive's sign-in state for the media archive (decision 77). It is one connection, apart
//! from the calendar accounts, so a revoked Drive grant marks only Drive. The state is core's
//! [`SourceConnection`] for the grant of one account, and every change goes through
//! `lifefs_core::connection::step`, as `lifefs_source_sdk::moved` applies it. Like the source
//! connections, it keeps no transition rows; the server logs each move.

use lifefs_core::connection::step;
use lifefs_core::{AuthProblem, SourceConnection, SourceConnectionEvent};
use lifefs_source_sdk::{event_at, moved};

use crate::{Result, Store};

/// The Drive connection and the Google account whose grant it holds. `account` is `None` when
/// no Google account is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveConnection {
    pub account: Option<String>,
    pub connection: SourceConnection,
}

/// What one Drive event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriveConnectionWrite {
    pub before: SourceConnection,
    pub after: SourceConnection,
}

impl Store {
    /// The Drive connection. `None` before the first Drive token request.
    ///
    /// # Errors
    /// [`crate::Error::Json`] for a stored state that does not parse, or [`crate::Error::Database`].
    pub async fn drive_connection(&self) -> Result<Option<DriveConnection>> {
        let row = sqlx::query!("SELECT account, state FROM drive_connection WHERE id = 1")
            .fetch_optional(&self.pool)
            .await?;
        row.map(|row| {
            Ok(DriveConnection {
                account: row.account,
                connection: serde_json::from_value(row.state)?,
            })
        })
        .transpose()
    }

    /// Applies `event` for the grant of `account`. A first event, or the first one after the
    /// Drive account changed, starts from "not signed in": the stored state was another
    /// account's. An event that start does not take, such as a network fault, says nothing
    /// about the grant, so nothing is written and the reply is `None`. An event a stored state
    /// does not take, such as a check result while paused, leaves it as it is.
    ///
    /// # Errors
    /// [`crate::Error::Json`] for a stored state that does not parse, or [`crate::Error::Database`].
    pub async fn apply_drive_event(
        &self,
        account: Option<&str>,
        event: &SourceConnectionEvent,
    ) -> Result<Option<DriveConnectionWrite>> {
        let mut transaction = self.pool.begin().await?;
        let stored =
            sqlx::query!("SELECT account, state FROM drive_connection WHERE id = 1 FOR UPDATE")
                .fetch_optional(&mut *transaction)
                .await?;
        let before = match stored {
            Some(row) if row.account.as_deref() == account => serde_json::from_value(row.state)?,
            Some(_) | None => {
                let start = SourceConnection::NeedsAuth {
                    problem: AuthProblem::NotSignedIn,
                    since: event_at(event),
                };
                if step(&start, event).is_err() {
                    return Ok(None);
                }
                start
            }
        };
        let after = moved(before, event);
        sqlx::query!(
            "INSERT INTO drive_connection (id, account, state) VALUES (1, $1, $2)
             ON CONFLICT (id) DO UPDATE
             SET account = EXCLUDED.account, state = EXCLUDED.state, updated_at = now()",
            account,
            serde_json::to_value(after)?,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(Some(DriveConnectionWrite { before, after }))
    }
}
