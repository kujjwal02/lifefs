//! Google accounts (decision 109): one row per account, keyed by email, with its use switches and
//! calendar match order; the grants whose refresh tokens the secrets table holds; the one
//! account, or none, that keeps recordings; and each account's Drive connection.
//!
//! An address is matched case-insensitively, as Google does, and keeps the spelling it was first
//! stored with: the account's secrets name it as their subject.

mod drive_connection;
mod sign_in;

use lifefs_core::{
    ClosedSet as _, GoogleUse, GrantToken, RecordingsKeeper, SourceKind, UseSwitch,
    VariantArray as _,
};

use crate::{Result, Store};

pub use drive_connection::DriveConnectionWrite;
pub use sign_in::{AccountArrival, SignInRecord, SignInWrite};

/// One stored grant: which secret holds its refresh token, and the scopes Google listed for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountGrant {
    pub token: GrantToken,
    pub scopes: Vec<String>,
}

/// One Google account as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleAccount {
    pub email: String,
    pub calendar: UseSwitch,
    pub drive_playback: UseSwitch,
    /// The grants whose tokens the secrets table holds, the account's own token first.
    pub grants: Vec<AccountGrant>,
}

impl GoogleAccount {
    #[must_use]
    pub const fn use_switch(&self, google_use: GoogleUse) -> UseSwitch {
        match google_use {
            GoogleUse::Calendar => self.calendar,
            GoogleUse::DrivePlayback => self.drive_playback,
        }
    }
}

/// The outcome of a match order write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchOrderWrite {
    Written,
    /// The list does not name every account exactly once. Nothing was written.
    NotEveryAccount,
}

struct AccountRow {
    email: String,
    calendar_use: String,
    drive_playback_use: String,
}

struct GrantRow {
    email: String,
    token_kind: String,
    scopes: Vec<String>,
}

fn accounts_of(rows: Vec<AccountRow>, grants: Vec<GrantRow>) -> Result<Vec<GoogleAccount>> {
    let mut accounts = rows
        .into_iter()
        .map(|row| {
            Ok(GoogleAccount {
                calendar: row.calendar_use.parse()?,
                drive_playback: row.drive_playback_use.parse()?,
                email: row.email,
                grants: Vec::new(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    for grant in grants {
        let token: GrantToken = grant.token_kind.parse()?;
        if let Some(account) = accounts
            .iter_mut()
            .find(|account| account.email == grant.email)
        {
            account.grants.push(AccountGrant {
                token,
                scopes: grant.scopes,
            });
        }
    }
    for account in &mut accounts {
        account.grants.sort_by_key(|grant| grant.token);
    }
    Ok(accounts)
}

impl Store {
    /// Every Google account, in calendar match order.
    ///
    /// # Errors
    /// [`crate::Error::StoredVariant`] for a stored switch that does not parse, or
    /// [`crate::Error::Database`].
    pub async fn google_accounts(&self) -> Result<Vec<GoogleAccount>> {
        let rows = sqlx::query_as!(
            AccountRow,
            "SELECT email, calendar_use, drive_playback_use FROM google_accounts
             ORDER BY match_position"
        )
        .fetch_all(&self.pool)
        .await?;
        let grants = sqlx::query_as!(
            GrantRow,
            "SELECT email, token_kind, scopes FROM google_account_grants"
        )
        .fetch_all(&self.pool)
        .await?;
        accounts_of(rows, grants)
    }

    /// The account with this address, matched case-insensitively.
    ///
    /// # Errors
    /// As [`Self::google_accounts`].
    pub async fn google_account(&self, email: &str) -> Result<Option<GoogleAccount>> {
        let rows = sqlx::query_as!(
            AccountRow,
            "SELECT email, calendar_use, drive_playback_use FROM google_accounts
             WHERE lower(email) = lower($1)",
            email,
        )
        .fetch_all(&self.pool)
        .await?;
        let grants = sqlx::query_as!(
            GrantRow,
            "SELECT email, token_kind, scopes FROM google_account_grants
             WHERE lower(email) = lower($1)",
            email,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(accounts_of(rows, grants)?.into_iter().next())
    }

    /// The accounts whose Calendar use is on, in match order: the calendar source pulls them,
    /// and on an equal match the first one names the call.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn calendar_match_order(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar!(
            "SELECT email FROM google_accounts WHERE calendar_use = 'on' ORDER BY match_position"
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Sets one use's switch. `false` when no account has the address.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn set_google_use(
        &self,
        email: &str,
        google_use: GoogleUse,
        switch: UseSwitch,
    ) -> Result<bool> {
        let switch = switch.as_str();
        let updated = match google_use {
            GoogleUse::Calendar => sqlx::query!(
                "UPDATE google_accounts SET calendar_use = $2 WHERE lower(email) = lower($1)",
                email,
                switch,
            ),
            GoogleUse::DrivePlayback => sqlx::query!(
                "UPDATE google_accounts SET drive_playback_use = $2 WHERE lower(email) = lower($1)",
                email,
                switch,
            ),
        }
        .execute(&self.pool)
        .await?;
        Ok(updated.rows_affected() == 1)
    }

    /// Sets the calendar match order. `emails` must name every account exactly once, matched
    /// case-insensitively.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn set_google_match_order(&self, emails: &[String]) -> Result<MatchOrderWrite> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query!("SET CONSTRAINTS google_accounts_match_position_key DEFERRED")
            .execute(&mut *transaction)
            .await?;
        let updated = sqlx::query!(
            "UPDATE google_accounts SET match_position = listed.position::integer
             FROM unnest($1::text[]) WITH ORDINALITY AS listed (email, position)
             WHERE lower(google_accounts.email) = lower(listed.email)",
            emails,
        )
        .execute(&mut *transaction)
        .await?;
        let account_count =
            sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM google_accounts"#)
                .fetch_one(&mut *transaction)
                .await?;
        let is_every_account = usize::try_from(account_count).ok() == Some(emails.len())
            && updated.rows_affected() == u64::try_from(emails.len()).unwrap_or(u64::MAX);
        if !is_every_account {
            return Ok(MatchOrderWrite::NotEveryAccount);
        }
        // A name listed twice leaves two rows on one position, and the deferred check fails.
        match transaction.commit().await {
            Ok(()) => Ok(MatchOrderWrite::Written),
            Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
                Ok(MatchOrderWrite::NotEveryAccount)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Removes the account, its grants and their secrets, its Drive connection, its calendar
    /// connection, and its place as the recordings keeper, in one transaction. A removed keeper
    /// turns the archive off in the same transaction. Observations it brought in stay. `None`
    /// when no account has the address; otherwise the stored spelling.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn remove_google_account(&self, email: &str) -> Result<Option<String>> {
        let mut transaction = self.pool.begin().await?;
        let removed = sqlx::query_scalar!(
            "DELETE FROM google_accounts WHERE lower(email) = lower($1) RETURNING email",
            email,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(removed) = removed else {
            return Ok(None);
        };
        let token_kinds: Vec<&str> = GrantToken::VARIANTS.iter().map(|t| t.as_str()).collect();
        sqlx::query!(
            "DELETE FROM secrets WHERE kind = ANY($1::text[]) AND subject = $2",
            &token_kinds as &[&str],
            removed,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "DELETE FROM source_connections WHERE source_kind = $1 AND account = $2",
            SourceKind::GoogleCalendar.as_str(),
            removed,
        )
        .execute(&mut *transaction)
        .await?;
        archive_off_without_keeper(&mut transaction).await?;
        transaction.commit().await?;
        Ok(Some(removed))
    }

    /// The account that keeps new recordings.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn recordings_keeper(&self) -> Result<RecordingsKeeper> {
        let email = sqlx::query_scalar!("SELECT email FROM google_recordings_keeper WHERE id = 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(email.map_or(RecordingsKeeper::NoAccount, RecordingsKeeper::Account))
    }

    /// Chooses the account that keeps new recordings. `false` when the chosen address names no
    /// account; nothing changes then. No account turns the archive off in the same transaction:
    /// it has nowhere to upload.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn set_recordings_keeper(&self, keeper: &RecordingsKeeper) -> Result<bool> {
        match keeper {
            RecordingsKeeper::Account(email) => {
                let chosen = sqlx::query!(
                    "INSERT INTO google_recordings_keeper (id, email)
                     SELECT 1, email FROM google_accounts WHERE lower(email) = lower($1)
                     ON CONFLICT (id) DO UPDATE SET email = EXCLUDED.email, chosen_at = now()",
                    email,
                )
                .execute(&self.pool)
                .await?;
                Ok(chosen.rows_affected() == 1)
            }
            RecordingsKeeper::NoAccount => {
                let mut transaction = self.pool.begin().await?;
                sqlx::query!("DELETE FROM google_recordings_keeper")
                    .execute(&mut *transaction)
                    .await?;
                archive_off_without_keeper(&mut transaction).await?;
                transaction.commit().await?;
                Ok(true)
            }
        }
    }
}

/// Sets settings `media.archive_enabled` to false, with a new revision, when no account keeps
/// recordings. One field, written in the caller's transaction, so no other settings edit is
/// overwritten and the keeper and the archive never disagree.
async fn archive_off_without_keeper(connection: &mut sqlx::PgConnection) -> Result<()> {
    sqlx::query!(
        "UPDATE settings
         SET document = jsonb_set(document, '{media,archive_enabled}', 'false'),
             revision = revision + 1,
             updated_at = now()
         WHERE id
           AND document -> 'media' -> 'archive_enabled' = 'true'::jsonb
           AND NOT EXISTS (SELECT 1 FROM google_recordings_keeper)"
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}
