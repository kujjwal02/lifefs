//! Google accounts (decision 109): one row per account, keyed by email, with its use switches and
//! calendar match order; the grants whose refresh tokens the secrets table holds; the Drive copy,
//! off or on to one account; and each account's Drive connection and calendar connection.
//!
//! An address is matched case-insensitively, as Google does, and keeps the spelling it was first
//! stored with: the account's secrets name it as their subject.
//!
//! Google revokes a grant, one account under one OAuth client, so the store records per account
//! whether meeting-capture holds a grant under a client id (`meeting_capture_grants`), never where
//! one token came from. A grant is shared while the stored client id equals the recorded one.

pub(crate) mod drive_connection;
mod grants;
mod removal;
mod sign_in;

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet as _, DriveCopy, GoogleEmail, GoogleUse, GrantScopes, GrantToken,
    SourceConnectionEvent, SourceKind, UseSwitch,
};
use lifefs_source_sdk::ConnectionKey;

use crate::sources::apply_event_in;
use crate::{Error, Result, Store};

pub use drive_connection::DriveConnectionWrite;
pub use grants::{SealedGoogleToken, StrayHome, StrayToken};
pub use sign_in::{AccountArrival, AuthorizedConnection, SignInRecord, SignInWrite, TokenSource};

/// Whether meeting-capture holds a Google grant for an account under an OAuth client. A revoke
/// of lifefs's token ends a shared grant, and with it meeting-capture's access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantSharing {
    /// `meeting_capture_grants` names the account with the client.
    SharedWithMeetingCapture,
    NotShared,
}

impl GrantSharing {
    /// From the store's `EXISTS` over `meeting_capture_grants`.
    pub(crate) const fn of(is_shared: bool) -> Self {
        if is_shared {
            Self::SharedWithMeetingCapture
        } else {
            Self::NotShared
        }
    }
}

/// One stored grant: which secret holds its refresh token, and the scopes it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountGrant {
    pub token: GrantToken,
    pub scopes: Vec<String>,
    pub scopes_from: GrantScopes,
}

/// One Google account as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleAccount {
    pub email: GoogleEmail,
    pub calendar: UseSwitch,
    pub drive_playback: UseSwitch,
    /// The grants whose tokens the secrets table holds, the account's own token first.
    pub grants: Vec<AccountGrant>,
    /// Whether meeting-capture holds a grant for the account under the stored OAuth client.
    pub sharing: GrantSharing,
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

/// A removed account: its stored spelling and the sealed refresh tokens the removal deleted,
/// which the caller revokes at Google after the commit.
#[derive(Debug, Clone)]
pub struct RemovedAccount {
    pub email: GoogleEmail,
    /// Each with the spelling its seal binds, which may differ from the account's in case.
    pub tokens: Vec<SealedGoogleToken>,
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
    is_shared: bool,
}

struct GrantRow {
    email: String,
    token_kind: String,
    scopes: Vec<String>,
    scopes_source: String,
}

fn stored_email(text: &str) -> Result<GoogleEmail> {
    GoogleEmail::parse(text).map_err(|_| Error::Corrupt {
        field: "google_accounts.email",
    })
}

/// [`Store::google_accounts`] on a connection the caller holds, for one transaction over many
/// tables.
pub(crate) async fn google_accounts_in(
    connection: &mut sqlx::PgConnection,
) -> Result<Vec<GoogleAccount>> {
    let rows = sqlx::query_as!(
        AccountRow,
        r#"SELECT email, calendar_use, drive_playback_use,
                  EXISTS (SELECT 1 FROM meeting_capture_grants AS shared
                          JOIN settings
                            ON shared.client_id = settings.document -> 'google' ->> 'client_id'
                          WHERE lower(shared.email) = lower(google_accounts.email))
                    AS "is_shared!"
           FROM google_accounts
           ORDER BY match_position"#
    )
    .fetch_all(&mut *connection)
    .await?;
    let grants = sqlx::query_as!(
        GrantRow,
        "SELECT grants.email, grants.token_kind, grants.scopes, grants.scopes_source
         FROM google_account_grants AS grants
         JOIN secrets ON secrets.kind = grants.token_kind AND secrets.subject = grants.email"
    )
    .fetch_all(connection)
    .await?;
    accounts_of(rows, grants)
}

/// [`Store::drive_copy`] on a connection the caller holds, for one transaction over many tables.
pub(crate) async fn drive_copy_in(connection: &mut sqlx::PgConnection) -> Result<DriveCopy> {
    let keeper = sqlx::query_scalar!("SELECT keeper FROM google_drive_copy WHERE id = 1")
        .fetch_optional(connection)
        .await?;
    Ok(match keeper {
        Some(keeper) => DriveCopy::On {
            keeper: stored_email(&keeper)?,
        },
        None => DriveCopy::Off,
    })
}

fn accounts_of(rows: Vec<AccountRow>, grants: Vec<GrantRow>) -> Result<Vec<GoogleAccount>> {
    let mut accounts = rows
        .into_iter()
        .map(|row| {
            Ok(GoogleAccount {
                calendar: row.calendar_use.parse()?,
                drive_playback: row.drive_playback_use.parse()?,
                email: stored_email(&row.email)?,
                grants: Vec::new(),
                sharing: GrantSharing::of(row.is_shared),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    for grant in grants {
        let token: GrantToken = grant.token_kind.parse()?;
        let scopes_from: GrantScopes = grant.scopes_source.parse()?;
        if let Some(account) = accounts
            .iter_mut()
            .find(|account| account.email.is_spelled(&grant.email))
        {
            account.grants.push(AccountGrant {
                token,
                scopes: grant.scopes,
                scopes_from,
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
        let mut connection = self.pool.acquire().await?;
        google_accounts_in(&mut connection).await
    }

    /// The account with this address, matched case-insensitively.
    ///
    /// # Errors
    /// As [`Self::google_accounts`].
    pub async fn google_account(&self, email: &str) -> Result<Option<GoogleAccount>> {
        let rows = sqlx::query_as!(
            AccountRow,
            r#"SELECT email, calendar_use, drive_playback_use,
                      EXISTS (SELECT 1 FROM meeting_capture_grants AS shared
                              JOIN settings
                                ON shared.client_id = settings.document -> 'google' ->> 'client_id'
                              WHERE lower(shared.email) = lower(google_accounts.email))
                        AS "is_shared!"
               FROM google_accounts
               WHERE lower(email) = lower($1)"#,
            email,
        )
        .fetch_all(&self.pool)
        .await?;
        let grants = sqlx::query_as!(
            GrantRow,
            "SELECT grants.email, grants.token_kind, grants.scopes, grants.scopes_source
             FROM google_account_grants AS grants
             JOIN secrets ON secrets.kind = grants.token_kind AND secrets.subject = grants.email
             WHERE lower(grants.email) = lower($1)",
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

    /// Sets one use's switch. `false` when no account has the address. A Calendar switch also
    /// pauses or resumes the account's calendar connection, in the same transaction, so the
    /// switch and the connection never disagree.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Json`] for a stored connection state that
    /// does not parse.
    pub async fn set_google_use(
        &self,
        email: &str,
        google_use: GoogleUse,
        switch: UseSwitch,
        at: Timestamp,
    ) -> Result<bool> {
        let mut transaction = self.pool.begin().await?;
        let stored = match google_use {
            GoogleUse::Calendar => sqlx::query_scalar!(
                "UPDATE google_accounts SET calendar_use = $2 WHERE lower(email) = lower($1)
                 RETURNING email",
                email,
                switch.as_str(),
            ),
            GoogleUse::DrivePlayback => sqlx::query_scalar!(
                "UPDATE google_accounts SET drive_playback_use = $2 WHERE lower(email) = lower($1)
                 RETURNING email",
                email,
                switch.as_str(),
            ),
        }
        .fetch_optional(&mut *transaction)
        .await?;
        let Some(stored) = stored else {
            return Ok(false);
        };
        if google_use == GoogleUse::Calendar {
            let event = match switch {
                UseSwitch::On => SourceConnectionEvent::ResumeRequested { at },
                UseSwitch::Off => SourceConnectionEvent::PauseRequested { at },
            };
            apply_event_in(&mut transaction, &calendar_key(stored), &event).await?;
        }
        transaction.commit().await?;
        Ok(true)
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

    /// The Drive copy: off, or on to the account that keeps new recordings.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Corrupt`] for a stored keeper that is no
    /// address.
    pub async fn drive_copy(&self) -> Result<DriveCopy> {
        let mut connection = self.pool.acquire().await?;
        drive_copy_in(&mut connection).await
    }

    /// Sets the Drive copy. On names an account by any spelling; `false` when it names none,
    /// and nothing changes then. One statement each, so a concurrent removal of the keeper
    /// either runs first, and this finds no account, or deletes the row this wrote.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn set_drive_copy(&self, copy: &DriveCopy) -> Result<bool> {
        match copy {
            DriveCopy::On { keeper } => {
                let chosen = sqlx::query!(
                    "INSERT INTO google_drive_copy (id, keeper)
                     SELECT 1, email FROM google_accounts WHERE lower(email) = lower($1)
                     ON CONFLICT (id) DO UPDATE SET keeper = EXCLUDED.keeper, turned_on_at = now()",
                    keeper.as_str(),
                )
                .execute(&self.pool)
                .await?;
                Ok(chosen.rows_affected() == 1)
            }
            DriveCopy::Off => {
                sqlx::query!("DELETE FROM google_drive_copy")
                    .execute(&self.pool)
                    .await?;
                Ok(true)
            }
        }
    }
}

/// The calendar connection of the account spelled `email` as stored.
fn calendar_key(email: String) -> ConnectionKey {
    ConnectionKey {
        kind: SourceKind::GoogleCalendar,
        account: email,
    }
}
