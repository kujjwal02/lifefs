//! A finished Google sign-in, stored in one transaction: the account (new, or found by its
//! address), its sealed refresh token, its grant, the uses the sign-in turned on, and the
//! connections the new grant moves. The transaction first checks that the OAuth client that
//! issued the token is still the stored one.

use jiff::Timestamp;
use lifefs_core::{
    ClosedSet as _, GoogleUse, GrantScopes, GrantToken, SourceConnection, SourceConnectionEvent,
    SourceKind, UseSwitch,
};
use lifefs_settings::{SealedSecret, SecretKind};
use sqlx::PgConnection;

use super::calendar_key;
use super::drive_connection::apply_drive_event_in;
use super::grants::record_meeting_capture_grants_in;
use crate::sources::apply_event_in;
use crate::{Result, Store};

/// A connection a sign-in's grant serves, so the sign-in marks it signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizedConnection {
    /// The grant holds the calendar scope.
    Calendar,
    /// The grant holds `drive.file`.
    Drive,
}

/// Who signed in to get a sign-in's refresh token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    /// lifefs's own sign-in, from the app or the CLI browser flow.
    LifefsSignIn,
    /// meeting-capture's sign-in on the same OAuth client, piped in by
    /// `lifefs sources sign-in --import-account`: meeting-capture holds the same grant.
    MeetingCapture,
}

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
    /// Who signed in. `MeetingCapture` records that meeting-capture shares the grant under
    /// `client_id`; `LifefsSignIn` leaves that record as it is.
    pub source: TokenSource,
    /// The uses the sign-in asked for. Each is switched on even when Google did not grant its
    /// scope: the use's health then names the missing scope.
    pub turn_on: &'a [GoogleUse],
    /// The connections the new grant serves.
    pub authorized: &'a [AuthorizedConnection],
    /// When Google's reply came.
    pub at: Timestamp,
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
        store_token_in(&mut transaction, &record).await?;
        match record.source {
            TokenSource::LifefsSignIn => {}
            TokenSource::MeetingCapture => {
                let email = [record.email.to_owned()];
                record_meeting_capture_grants_in(&mut transaction, &email, record.client_id)
                    .await?;
            }
        }
        replace_grant(&mut transaction, record.email, record.scopes).await?;
        let switched_on = turn_uses_on(&mut transaction, record.email, record.turn_on).await?;
        move_connections_in(&mut transaction, &record, &switched_on).await?;
        transaction.commit().await?;
        Ok(SignInWrite::Recorded {
            arrival,
            switched_on,
        })
    }

    /// Adds the Google accounts meeting-capture signed in, as the store migration
    /// `google_accounts` maps the old settings keys: the calendar accounts in order with
    /// Calendar on, and the Drive account with Drive playback on. The Drive copy stays off: an mc
    /// record is no consent for lifefs to upload. Only into an empty accounts table: once lifefs
    /// holds an account, the owner's own accounts and switches stay, as every imported setting
    /// lifefs has set stays (decision 100). [`Self::import_google_token`] adds each imported
    /// token with its grant.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Json`] when a connection state does not
    /// encode.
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
             WHERE strpos(listed.email, '@') > 0
             ON CONFLICT ((lower(email))) DO NOTHING",
            calendar,
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
             SELECT $1, 'off', 'on', COALESCE(max(match_position), 0) + 1 FROM google_accounts
             WHERE strpos($1::text, '@') > 0
             ON CONFLICT ((lower(email))) DO NOTHING",
            drive,
        )
        .execute(&mut *transaction)
        .await?;
        let added = sqlx::query_scalar!("SELECT email FROM google_accounts")
            .fetch_all(&mut *transaction)
            .await?;
        let at = Timestamp::now();
        for email in &added {
            add_calendar_connection(&mut transaction, email, at).await?;
        }
        transaction.commit().await?;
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
        "INSERT INTO google_account_grants (email, token_kind, scopes, scopes_source)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (email, token_kind) DO UPDATE
         SET scopes = EXCLUDED.scopes, scopes_source = EXCLUDED.scopes_source, granted_at = now()",
        email,
        GrantToken::Account.as_str(),
        scopes,
        GrantScopes::GoogleReply.as_str(),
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

/// Adds the account's calendar connection, healthy from `at`, when it has none. The accounts
/// module keeps these rows: a pull never adds one (`SourceKind::has_account_kept_connections`).
pub(super) async fn add_calendar_connection(
    connection: &mut PgConnection,
    email: &str,
    at: Timestamp,
) -> Result<()> {
    let initial = serde_json::to_value(SourceConnection::Healthy { since: at })?;
    sqlx::query!(
        "INSERT INTO source_connections (source_kind, account, state) VALUES ($1, $2, $3)
         ON CONFLICT (source_kind, account) DO NOTHING",
        SourceKind::GoogleCalendar.as_str(),
        email,
        initial,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

async fn store_token_in(connection: &mut PgConnection, record: &SignInRecord<'_>) -> Result<()> {
    sqlx::query!(
        "INSERT INTO secrets (kind, subject, nonce, ciphertext)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (kind, subject) DO UPDATE
             SET nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = now()",
        SecretKind::GoogleRefreshToken.as_str(),
        record.email,
        record.sealed_token.nonce,
        record.sealed_token.ciphertext,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Adds the account's calendar connection when it has none, resumes it when the sign-in
/// switched Calendar on again, and marks each connection the grant serves signed in.
async fn move_connections_in(
    connection: &mut PgConnection,
    record: &SignInRecord<'_>,
    switched_on: &[GoogleUse],
) -> Result<()> {
    add_calendar_connection(&mut *connection, record.email, record.at).await?;
    let calendar = calendar_key(record.email.to_owned());
    if switched_on.contains(&GoogleUse::Calendar) {
        let resume = SourceConnectionEvent::ResumeRequested { at: record.at };
        apply_event_in(&mut *connection, &calendar, &resume).await?;
    }
    let authorized = SourceConnectionEvent::Authorized { at: record.at };
    for served in record.authorized {
        match served {
            AuthorizedConnection::Calendar => {
                apply_event_in(&mut *connection, &calendar, &authorized).await?;
            }
            AuthorizedConnection::Drive => {
                apply_drive_event_in(&mut *connection, record.email, &authorized).await?;
            }
        }
    }
    Ok(())
}
