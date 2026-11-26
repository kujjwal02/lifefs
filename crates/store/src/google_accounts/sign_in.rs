//! A finished Google sign-in, stored in one transaction: the account (new, or found by its
//! address), its sealed refresh token, its grant, and the uses the sign-in turned on. The
//! transaction first checks that the OAuth client that issued the token is still the stored one.

use lifefs_core::{ClosedSet as _, GoogleUse, GrantToken, UseSwitch};
use lifefs_settings::{SealedSecret, SecretKind};
use sqlx::PgConnection;

use crate::{Result, Store};

/// What a sign-in stores.
#[derive(Debug, Clone, Copy)]
pub struct SignInRecord<'a> {
    /// The stored spelling when the account exists, else Google's. The token is sealed for it.
    pub email: &'a str,
    /// Every scope Google listed for the new refresh token.
    pub scopes: &'a [String],
    /// The account's refresh token, sealed for `google_refresh_token` and `email`.
    pub sealed_token: &'a SealedSecret,
    /// The OAuth client id the sign-in ran with.
    pub client_id: &'a str,
    /// The uses the sign-in asked for. Each is switched on even when Google did not grant its
    /// scope: the use's health then names the missing scope.
    pub turn_on: &'a [GoogleUse],
}

/// Whether the sign-in added an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountArrival {
    Added,
    /// The same address signed in again; its row and position stay.
    SignedInAgain,
}

/// What storing a sign-in did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInWrite {
    Recorded {
        arrival: AccountArrival,
        /// The uses that were off and are now on.
        switched_on: Vec<GoogleUse>,
    },
    /// The OAuth client changed while the owner was on Google's page. The token belongs to the
    /// old client, so nothing was stored.
    ClientChanged,
}

impl Store {
    /// Stores a finished sign-in. The new grant replaces the account's own grant, and its old
    /// split Drive grant when the new scopes cover it: Google's incremental consent put every
    /// scope the account granted into the new token.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_google_sign_in(&self, record: SignInRecord<'_>) -> Result<SignInWrite> {
        let mut transaction = self.pool.begin().await?;
        // Held to the commit, so a client change waits for this sign-in or this sign-in sees it.
        let stored_client = sqlx::query_scalar!(
            "SELECT document -> 'google' ->> 'client_id' FROM settings WHERE id FOR SHARE"
        )
        .fetch_optional(&mut *transaction)
        .await?
        .flatten();
        if stored_client.as_deref() != Some(record.client_id) {
            return Ok(SignInWrite::ClientChanged);
        }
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
        sqlx::query!(
            "INSERT INTO secrets (kind, subject, nonce, ciphertext) VALUES ($1, $2, $3, $4)
             ON CONFLICT (kind, subject) DO UPDATE
                 SET nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = now()",
            SecretKind::GoogleRefreshToken.as_str(),
            record.email,
            record.sealed_token.nonce,
            record.sealed_token.ciphertext,
        )
        .execute(&mut *transaction)
        .await?;
        replace_grant(&mut transaction, record.email, record.scopes).await?;
        let switched_on = turn_uses_on(&mut transaction, record.email, record.turn_on).await?;
        transaction.commit().await?;
        Ok(SignInWrite::Recorded {
            arrival,
            switched_on,
        })
    }

    /// Adds the Google accounts meeting-capture signed in, as the store migration
    /// `google_accounts` maps the old settings keys: the calendar accounts in order with
    /// Calendar on, the Drive account with Drive playback on, and the Drive account as the
    /// recordings keeper. Only into an empty accounts table: once lifefs holds an account, the
    /// owner's own accounts, switches and keeper stay, as every imported setting lifefs has set
    /// stays (decision 100). [`Self::import_google_grant`] adds each imported token's grant.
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
        let stored_count =
            sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM google_accounts"#)
                .fetch_one(&mut *transaction)
                .await?;
        if stored_count > 0 {
            return Ok(());
        }
        sqlx::query!(
            "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
             SELECT listed.email,
                    'on',
                    CASE WHEN lower(listed.email) = lower($2) THEN 'on' ELSE 'off' END,
                    listed.position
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
            "INSERT INTO google_recordings_keeper (id, email)
             SELECT 1, email FROM google_accounts WHERE lower(email) = lower($1)",
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Records the grant of a refresh token meeting-capture signed in, once its secret is
    /// stored, with the one scope mc's sign-in of that kind asked. The secret's subject must be
    /// the account's stored spelling, since the seal binds it. No such account, or a grant
    /// already stored, writes nothing.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn import_google_grant(&self, email: &str, token: GrantToken) -> Result<()> {
        let scope = match token {
            GrantToken::Account => "https://www.googleapis.com/auth/calendar.events.readonly",
            GrantToken::SplitDrive => "https://www.googleapis.com/auth/drive.file",
        };
        sqlx::query!(
            "INSERT INTO google_account_grants (email, token_kind, scopes)
             SELECT email, $2, ARRAY[$3::text] FROM google_accounts WHERE email = $1
             ON CONFLICT (email, token_kind) DO NOTHING",
            email,
            token.as_str(),
            scope,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Stores the new grant as the account's own. Drops the split Drive grant and its secret when
/// the new scopes cover the split grant's, so no scope the account held is lost.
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
    let dropped = sqlx::query!(
        "DELETE FROM google_account_grants
         WHERE email = $1 AND token_kind = $2 AND scopes <@ $3::text[]",
        email,
        split_drive,
        scopes,
    )
    .execute(&mut *connection)
    .await?;
    if dropped.rows_affected() == 1 {
        sqlx::query!(
            "DELETE FROM secrets WHERE kind = $2 AND subject = $1",
            email,
            split_drive,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// Switches `uses` on and returns those that were off.
async fn turn_uses_on(
    connection: &mut PgConnection,
    email: &str,
    uses: &[GoogleUse],
) -> Result<Vec<GoogleUse>> {
    let (on, off) = (UseSwitch::On.as_str(), UseSwitch::Off.as_str());
    let mut switched_on = Vec::new();
    for google_use in uses {
        let changed = match google_use {
            GoogleUse::Calendar => sqlx::query!(
                "UPDATE google_accounts SET calendar_use = $2 WHERE email = $1 AND calendar_use = $3",
                email,
                on,
                off,
            ),
            GoogleUse::DrivePlayback => sqlx::query!(
                "UPDATE google_accounts SET drive_playback_use = $2
                 WHERE email = $1 AND drive_playback_use = $3",
                email,
                on,
                off,
            ),
        }
        .execute(&mut *connection)
        .await?;
        if changed.rows_affected() == 1 {
            switched_on.push(*google_use);
        }
    }
    Ok(switched_on)
}
