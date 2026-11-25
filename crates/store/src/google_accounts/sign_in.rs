//! A finished Google sign-in, stored in one transaction: the account (new, or found by its
//! address), its grant, the uses the sign-in turned on, and a claim to keep recordings. The
//! caller seals the refresh token into the account's secret first.

use lifefs_core::{ClosedSet as _, GoogleUse, GrantToken, RecordingsKeeper, UseSwitch};

use sqlx::PgConnection;

use crate::{Result, Store};

/// Whether a sign-in makes its account keep recordings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeeperClaim {
    /// Keep recordings when no account does yet: the first account with Drive access.
    WhenNoAccountKeeps,
    Never,
}

/// What a sign-in stores.
#[derive(Debug, Clone, Copy)]
pub struct SignInRecord<'a> {
    /// The stored spelling when the account exists, else Google's.
    pub email: &'a str,
    /// Every scope Google listed for the new refresh token.
    pub scopes: &'a [String],
    /// The uses to switch on: those the sign-in asked for and Google granted.
    pub turn_on: &'a [GoogleUse],
    pub keeper_claim: KeeperClaim,
}

/// Whether the sign-in added an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountArrival {
    Added,
    /// The same address signed in again; its row and switches stay.
    SignedInAgain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSignIn {
    pub arrival: AccountArrival,
    /// The account that keeps recordings after the sign-in.
    pub keeper: RecordingsKeeper,
}

impl Store {
    /// Stores a finished sign-in. The new grant replaces the account's own grant and its old
    /// split Drive grant, whose secret goes too: Google's incremental consent put every scope
    /// the account granted into the new token.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_google_sign_in(&self, record: SignInRecord<'_>) -> Result<RecordedSignIn> {
        let mut transaction = self.pool.begin().await?;
        // One writer at a time, so two first sign-ins cannot take the same match position.
        sqlx::query!("LOCK TABLE google_accounts IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *transaction)
            .await?;
        let added = sqlx::query!(
            "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
             SELECT $1, 'off', 'off', COALESCE(max(match_position), 0) + 1 FROM google_accounts
             ON CONFLICT ((lower(email))) DO NOTHING",
            record.email,
        )
        .execute(&mut *transaction)
        .await?;
        let arrival = if added.rows_affected() == 1 {
            AccountArrival::Added
        } else {
            AccountArrival::SignedInAgain
        };
        replace_grant(&mut transaction, record.email, record.scopes).await?;
        turn_uses_on(&mut transaction, record.email, record.turn_on).await?;
        let keeper = claim_keeper(&mut transaction, record.email, record.keeper_claim).await?;
        transaction.commit().await?;
        Ok(RecordedSignIn { arrival, keeper })
    }

    /// Adds the Google accounts meeting-capture signed in, as the store migration
    /// `google_accounts` maps the old settings keys: the calendar accounts after the existing
    /// ones with Calendar on, the Drive account with Drive playback on, a grant for each refresh
    /// token already stored for an account, and the Drive account as the recordings keeper when
    /// no account keeps them. An account already stored keeps its switches and grants.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn import_google_accounts(
        &self,
        calendar: &[String],
        drive: Option<&str>,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query!("LOCK TABLE google_accounts IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *transaction)
            .await?;
        sqlx::query!(
            "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
             SELECT listed.email,
                    'on',
                    CASE WHEN listed.email = $2 THEN 'on' ELSE 'off' END,
                    (SELECT COALESCE(max(match_position), 0) FROM google_accounts) + listed.position
             FROM unnest($1::text[]) WITH ORDINALITY AS listed (email, position)
             ON CONFLICT ((lower(email))) DO NOTHING",
            calendar,
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
             SELECT $1, 'off', 'on', COALESCE(max(match_position), 0) + 1 FROM google_accounts
             WHERE $1::text IS NOT NULL
             ON CONFLICT ((lower(email))) DO NOTHING",
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO google_account_grants (email, token_kind, scopes)
             SELECT accounts.email, secrets.kind,
                    CASE secrets.kind
                      WHEN 'google_refresh_token'
                        THEN ARRAY['https://www.googleapis.com/auth/calendar.events.readonly']
                      ELSE ARRAY['https://www.googleapis.com/auth/drive.file']
                    END
             FROM google_accounts AS accounts
             JOIN secrets ON secrets.subject = accounts.email
               AND secrets.kind IN ('google_refresh_token', 'drive_refresh_token')
             WHERE accounts.email = ANY($1::text[]) OR accounts.email = $2
             ON CONFLICT (email, token_kind) DO NOTHING",
            calendar,
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO google_recordings_keeper (id, email)
             SELECT 1, email FROM google_accounts WHERE email = $1
             ON CONFLICT (id) DO NOTHING",
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
}

/// Stores the new grant as the account's own, and drops its split Drive grant and that secret.
async fn replace_grant(
    connection: &mut PgConnection,
    email: &str,
    scopes: &[String],
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO google_account_grants (email, token_kind, scopes) VALUES ($1, $2, $3)
         ON CONFLICT (email, token_kind) DO UPDATE
         SET scopes = EXCLUDED.scopes, granted_at = now()",
        email,
        GrantToken::Account.as_str(),
        scopes,
    )
    .execute(&mut *connection)
    .await?;
    let split_drive = GrantToken::SplitDrive.as_str();
    sqlx::query!(
        "DELETE FROM google_account_grants WHERE email = $1 AND token_kind = $2",
        email,
        split_drive,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "DELETE FROM secrets WHERE kind = $2 AND subject = $1",
        email,
        split_drive,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

async fn turn_uses_on(
    connection: &mut PgConnection,
    email: &str,
    uses: &[GoogleUse],
) -> Result<()> {
    let on = UseSwitch::On.as_str();
    for google_use in uses {
        match google_use {
            GoogleUse::Calendar => sqlx::query!(
                "UPDATE google_accounts SET calendar_use = $2 WHERE email = $1",
                email,
                on,
            ),
            GoogleUse::DrivePlayback => sqlx::query!(
                "UPDATE google_accounts SET drive_playback_use = $2 WHERE email = $1",
                email,
                on,
            ),
        }
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// Applies the claim and returns the keeper after it.
async fn claim_keeper(
    connection: &mut PgConnection,
    email: &str,
    claim: KeeperClaim,
) -> Result<RecordingsKeeper> {
    match claim {
        KeeperClaim::WhenNoAccountKeeps => {
            sqlx::query!(
                "INSERT INTO google_recordings_keeper (id, email) VALUES (1, $1)
                 ON CONFLICT (id) DO NOTHING",
                email,
            )
            .execute(&mut *connection)
            .await?;
        }
        KeeperClaim::Never => {}
    }
    let keeper = sqlx::query_scalar!("SELECT email FROM google_recordings_keeper WHERE id = 1")
        .fetch_optional(&mut *connection)
        .await?;
    Ok(keeper.map_or(RecordingsKeeper::NoAccount, RecordingsKeeper::Account))
}
