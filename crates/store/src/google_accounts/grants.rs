//! The refresh tokens no account spells as its own, and grants whose scopes were assumed. Both
//! come from older data: the settings keys the store migration `google_accounts` moved, and
//! meeting-capture's import. `GoogleAccounts` settles them at the server's start, since only it
//! holds the secret key and the OAuth client.

use lifefs_core::{ClosedSet as _, GoogleEmail, GrantScopes, GrantToken, VariantArray as _};
use lifefs_settings::SealedSecret;

use super::{GrantSharing, stored_email};
use crate::{Result, Store};

/// The secret kinds that hold a Google refresh token.
pub(super) fn token_kinds() -> Vec<&'static str> {
    GrantToken::VARIANTS
        .iter()
        .map(|token| token.as_str())
        .collect()
}

/// The scopes a sign-in of `token`'s kind asked before lifefs recorded Google's reply: the
/// calendar sign-in asked the calendar scope, the split Drive sign-in `drive.file`.
const fn assumed_scope(token: GrantToken) -> &'static str {
    match token {
        GrantToken::Account => "https://www.googleapis.com/auth/calendar.events.readonly",
        GrantToken::SplitDrive => "https://www.googleapis.com/auth/drive.file",
    }
}

/// A stored refresh token whose subject is no account's stored spelling.
#[derive(Debug, Clone)]
pub struct StrayToken {
    pub token: GrantToken,
    /// The address the seal binds.
    pub subject: String,
    pub sealed: SealedSecret,
    /// The account with the same address in another case. `None`: no account has the address.
    pub account: Option<GoogleEmail>,
}

/// One deleted refresh token, for a caller that revokes it.
#[derive(Debug, Clone)]
pub struct SealedGoogleToken {
    pub token: GrantToken,
    /// The address the seal binds.
    pub subject: String,
    pub sealed: SealedSecret,
    /// Whether meeting-capture shares the grant under the OAuth client that issued the token.
    pub sharing: GrantSharing,
}

/// Where a stray token goes.
#[derive(Debug, Clone)]
pub enum StrayHome {
    /// A new account with the token's own spelling and both uses off, last in the match order,
    /// so the owner sees it and can remove it with a revoke. The seal stays as it is.
    NewAccount,
    /// The account with the address in another case, with the token sealed again for its
    /// spelling.
    Resealed {
        account: GoogleEmail,
        sealed: SealedSecret,
    },
}

impl Store {
    /// Every Google refresh token whose subject no account spells exactly.
    ///
    /// # Errors
    /// [`crate::Error::Database`], [`crate::Error::StoredVariant`] or [`crate::Error::Corrupt`].
    pub async fn stray_google_tokens(&self) -> Result<Vec<StrayToken>> {
        let token_kinds = token_kinds();
        let rows = sqlx::query!(
            r#"SELECT secrets.kind, secrets.subject, secrets.nonce, secrets.ciphertext,
                      accounts.email AS "account?"
               FROM secrets
               LEFT JOIN google_accounts AS accounts
                 ON lower(accounts.email) = lower(secrets.subject)
               WHERE secrets.kind = ANY($1::text[])
                 AND NOT EXISTS (SELECT 1 FROM google_accounts WHERE email = secrets.subject)
               ORDER BY secrets.kind, secrets.subject"#,
            &token_kinds as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StrayToken {
                    token: row.kind.parse()?,
                    subject: row.subject,
                    sealed: SealedSecret {
                        nonce: row.nonce,
                        ciphertext: row.ciphertext,
                    },
                    account: row.account.as_deref().map(stored_email).transpose()?,
                })
            })
            .collect()
    }

    /// Gives `stray` an account, in one transaction, and adds its grant with assumed scopes when
    /// the account has none of that kind. A resealed token replaces no stored token: when the
    /// account holds one of the kind already, both came from one Google grant, which a revoke of
    /// either ends, so the stray copy is only deleted.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn adopt_stray_google_token(
        &self,
        stray: &StrayToken,
        home: &StrayHome,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        lock_client_in(&mut transaction).await?;
        sqlx::query!("LOCK TABLE google_accounts IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *transaction)
            .await?;
        let kind = stray.token.as_str();
        let account = home_in(&mut transaction, stray, home).await?;
        sqlx::query!(
            "INSERT INTO google_account_grants (email, token_kind, scopes, scopes_source)
             SELECT email, $2, ARRAY[$3::text], $4 FROM google_accounts WHERE email = $1
             ON CONFLICT (email, token_kind) DO NOTHING",
            account,
            kind,
            assumed_scope(stray.token),
            GrantScopes::Assumed.as_str(),
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Stores the scopes Google listed for an assumed grant. A grant a sign-in replaced
    /// meanwhile holds Google's own list already and stays.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_assumed_grant_scopes(
        &self,
        email: &GoogleEmail,
        token: GrantToken,
        scopes: &[String],
    ) -> Result<()> {
        sqlx::query!(
            "UPDATE google_account_grants SET scopes = $3, scopes_source = $4
             WHERE email = $1 AND token_kind = $2 AND scopes_source = $5",
            email.as_str(),
            token.as_str(),
            scopes,
            GrantScopes::GoogleReply.as_str(),
            GrantScopes::Assumed.as_str(),
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Stores a refresh token meeting-capture signed in, with its grant: the one scope mc's
    /// sign-in of that kind asked, marked assumed, in one transaction. The address matches the
    /// account in any case; a secret stored under another spelling is moved to the account's at
    /// the server's start. A token already stored for the slot stays, and with no such account,
    /// or a grant already stored, no grant is written. [`Self::record_meeting_capture_grants`]
    /// records that meeting-capture shares the grant.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn import_google_token(
        &self,
        token: GrantToken,
        subject: &str,
        sealed: &SealedSecret,
    ) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        lock_client_in(&mut transaction).await?;
        sqlx::query!(
            "INSERT INTO secrets (kind, subject, nonce, ciphertext)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (kind, subject) DO NOTHING",
            token.as_str(),
            subject,
            sealed.nonce,
            sealed.ciphertext,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!(
            "INSERT INTO google_account_grants (email, token_kind, scopes, scopes_source)
             SELECT email, $2, ARRAY[$3::text], $4 FROM google_accounts
             WHERE lower(email) = lower($1)
             ON CONFLICT (email, token_kind) DO NOTHING",
            subject,
            token.as_str(),
            assumed_scope(token),
            GrantScopes::Assumed.as_str(),
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Records that meeting-capture holds a grant for each of `emails` under the OAuth client
    /// `client_id`. A row already stored stays. A lifefs sign-in never removes one, so the fact
    /// outlives a sign-in again; removing the account does.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn record_meeting_capture_grants(
        &self,
        emails: &[String],
        client_id: &str,
    ) -> Result<()> {
        let mut connection = self.pool.acquire().await?;
        record_meeting_capture_grants_in(&mut connection, emails, client_id).await
    }
}

/// See [`Store::record_meeting_capture_grants`].
pub(super) async fn record_meeting_capture_grants_in(
    connection: &mut sqlx::PgConnection,
    emails: &[String],
    client_id: &str,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO meeting_capture_grants (email, client_id)
         SELECT listed.email, $2 FROM unnest($1::text[]) AS listed (email)
         WHERE strpos(listed.email, '@') > 0
         ON CONFLICT ((lower(email)), client_id) DO NOTHING",
        emails,
        client_id,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Holds the settings row to the commit, as a sign-in does, so a client change either waits for
/// this token write and deletes the token, or commits first and this write follows it.
async fn lock_client_in(connection: &mut sqlx::PgConnection) -> Result<()> {
    sqlx::query!("SELECT id FROM settings FOR SHARE")
        .fetch_optional(&mut *connection)
        .await?;
    Ok(())
}

/// Puts the stray token where `home` says, and returns the spelling of the account it belongs
/// to now.
async fn home_in(
    connection: &mut sqlx::PgConnection,
    stray: &StrayToken,
    home: &StrayHome,
) -> Result<String> {
    let kind = stray.token.as_str();
    Ok(match home {
        StrayHome::NewAccount => {
            sqlx::query!(
                "INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
                 SELECT $1, 'off', 'off', COALESCE(max(match_position), 0) + 1 FROM google_accounts
                 ON CONFLICT ((lower(email))) DO NOTHING",
                stray.subject,
            )
            .execute(&mut *connection)
            .await?;
            stray.subject.clone()
        }
        StrayHome::Resealed { account, sealed } => {
            sqlx::query!(
                "INSERT INTO secrets (kind, subject, nonce, ciphertext) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (kind, subject) DO NOTHING",
                kind,
                account.as_str(),
                sealed.nonce,
                sealed.ciphertext,
            )
            .execute(&mut *connection)
            .await?;
            sqlx::query!(
                "DELETE FROM secrets WHERE kind = $1 AND subject = $2",
                kind,
                stray.subject,
            )
            .execute(&mut *connection)
            .await?;
            account.as_str().to_owned()
        }
    })
}
