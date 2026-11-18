//! Devices and API tokens (decision 29). The store never sees a token in the clear: it keeps
//! the token's SHA-256.

use std::collections::BTreeSet;

use jiff::Timestamp;
use lifefs_core::{ClosedSet, DeviceId, TokenId, TokenScope};

use crate::{Error, Result, SecretHash, Store, clock};

/// What a token may do: a non-empty set of scopes (decision 29). The `Device` scope comes with
/// the device it belongs to, and only with it, so the two cannot disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenGrant {
    scopes: BTreeSet<TokenScope>,
    device: Option<DeviceId>,
}

impl TokenGrant {
    /// # Errors
    /// Returns [`Error::Invalid`] for an empty set, a `device` scope without a device, or a
    /// device without the `device` scope.
    pub fn new(scopes: BTreeSet<TokenScope>, device: Option<DeviceId>) -> Result<Self> {
        if scopes.is_empty() {
            return Err(Error::Invalid {
                field: "scopes",
                reason: "empty; valid options: device, admin, agent_read, agent_control",
            });
        }
        if scopes.contains(&TokenScope::Device) != device.is_some() {
            return Err(Error::Invalid {
                field: "device_id",
                reason: "required with the device scope and only with it",
            });
        }
        Ok(Self { scopes, device })
    }

    #[must_use]
    pub fn scopes(&self) -> &BTreeSet<TokenScope> {
        &self.scopes
    }

    #[must_use]
    pub fn device(&self) -> Option<DeviceId> {
        self.device
    }

    #[must_use]
    pub fn allows(&self, scope: TokenScope) -> bool {
        self.scopes.contains(&scope)
    }
}

/// A token to issue. A token with the `device` scope also enrols a device named `label`.
#[derive(Debug, Clone)]
pub struct NewToken {
    pub scopes: BTreeSet<TokenScope>,
    pub label: String,
    pub secret_hash: SecretHash,
}

/// What [`Store::issue_token`] stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssuedToken {
    pub id: TokenId,
    /// The device enrolled with a `device` token.
    pub device: Option<DeviceId>,
}

/// A token that is not revoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveToken {
    pub id: TokenId,
    pub grant: TokenGrant,
}

/// A stored token as `lifefs tokens list` shows it. Never the hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenListing {
    pub id: TokenId,
    pub label: String,
    pub grant: TokenGrant,
    /// The name of the device a `device` token belongs to.
    pub device_name: Option<String>,
    pub created_at: Timestamp,
    pub status: TokenStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStatus {
    Active,
    Revoked { at: Timestamp },
}

/// What [`Store::revoke_token`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    Revoked {
        at: Timestamp,
    },
    /// Revoked before; the first time stays.
    AlreadyRevoked {
        at: Timestamp,
    },
    NotFound,
}

impl Store {
    /// Stores a token, and for a `device` token its device, in one transaction, so a failed
    /// token insert leaves no device behind. The server and the CLI both issue through here.
    ///
    /// # Errors
    /// Returns [`Error::Invalid`] for an empty scope set, and [`Error::Database`] when a write
    /// fails, for one when the hash is already stored.
    pub async fn issue_token(&self, new: &NewToken) -> Result<IssuedToken> {
        let device = new
            .scopes
            .contains(&TokenScope::Device)
            .then(DeviceId::mint);
        let grant = TokenGrant::new(new.scopes.clone(), device)?;
        let id = TokenId::mint();
        let scopes: Vec<&str> = grant.scopes.iter().map(|scope| scope.as_str()).collect();
        let mut transaction = self.pool.begin().await?;
        if let Some(device) = device {
            sqlx::query!(
                "INSERT INTO devices (id, name) VALUES ($1, $2)",
                device.as_uuid(),
                new.label,
            )
            .execute(&mut *transaction)
            .await?;
        }
        sqlx::query!(
            "INSERT INTO api_tokens (id, scopes, device_id, label, secret_sha256)
             VALUES ($1, $2, $3, $4, $5)",
            id.as_uuid(),
            &scopes as &[&str],
            device.map(DeviceId::as_uuid),
            new.label,
            new.secret_hash.as_bytes().as_slice(),
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(IssuedToken { id, device })
    }

    /// The unrevoked token with this secret hash.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn active_token(&self, secret_hash: &SecretHash) -> Result<Option<ActiveToken>> {
        let row = sqlx::query!(
            "SELECT id, scopes, device_id FROM api_tokens
             WHERE secret_sha256 = $1 AND revoked_at IS NULL",
            secret_hash.as_bytes().as_slice(),
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let scopes = parse_scopes(&row.scopes)?;
        let grant = TokenGrant::new(scopes, row.device_id.map(DeviceId::from_uuid))
            .map_err(|_| Error::Corrupt { field: "scopes" })?;
        Ok(Some(ActiveToken {
            id: TokenId::from_uuid(row.id),
            grant,
        }))
    }

    /// Revokes a token. Its next request gets 401. Revoking twice keeps the first time.
    ///
    /// # Errors
    /// Returns [`Error::Database`] when the write fails.
    pub async fn revoke_token(&self, token: TokenId) -> Result<Revocation> {
        let mut transaction = self.pool.begin().await?;
        let found = sqlx::query_scalar!(
            "SELECT revoked_at FROM api_tokens WHERE id = $1 FOR UPDATE",
            token.as_uuid(),
        )
        .fetch_optional(&mut *transaction)
        .await?;
        let revocation = match found {
            None => Revocation::NotFound,
            Some(Some(at)) => Revocation::AlreadyRevoked {
                at: clock::from_db(at, "revoked_at")?,
            },
            Some(None) => {
                let at = sqlx::query_scalar!(
                    r#"UPDATE api_tokens SET revoked_at = now() WHERE id = $1
                       RETURNING revoked_at AS "revoked_at!""#,
                    token.as_uuid(),
                )
                .fetch_one(&mut *transaction)
                .await?;
                Revocation::Revoked {
                    at: clock::from_db(at, "revoked_at")?,
                }
            }
        };
        transaction.commit().await?;
        Ok(revocation)
    }

    /// Every token, the oldest first, revoked ones included.
    ///
    /// # Errors
    /// Returns [`Error::Database`] or a stored-value error.
    pub async fn list_tokens(&self) -> Result<Vec<TokenListing>> {
        let rows = sqlx::query!(
            r#"SELECT t.id, t.label, t.scopes, t.device_id, d.name AS "device_name?",
                      t.created_at, t.revoked_at
               FROM api_tokens t LEFT JOIN devices d ON d.id = t.device_id
               ORDER BY t.created_at, t.id"#,
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let scopes = parse_scopes(&row.scopes)?;
                let grant = TokenGrant::new(scopes, row.device_id.map(DeviceId::from_uuid))
                    .map_err(|_| Error::Corrupt { field: "scopes" })?;
                let status = match row.revoked_at {
                    None => TokenStatus::Active,
                    Some(at) => TokenStatus::Revoked {
                        at: clock::from_db(at, "revoked_at")?,
                    },
                };
                Ok(TokenListing {
                    id: TokenId::from_uuid(row.id),
                    label: row.label,
                    grant,
                    device_name: row.device_name,
                    created_at: clock::from_db(row.created_at, "created_at")?,
                    status,
                })
            })
            .collect()
    }
}

fn parse_scopes(stored: &[String]) -> Result<BTreeSet<TokenScope>> {
    Ok(stored
        .iter()
        .map(|scope| scope.parse())
        .collect::<std::result::Result<BTreeSet<TokenScope>, _>>()?)
}
