//! What the settings need from storage. `lifefs-store` implements it over Postgres and owns the
//! SQL; this crate never sees a connection.

use std::future::Future;

use crate::secret::{SealedSecret, SecretKind, SecretSlot};

/// The revision of the one settings row. Every write raises it by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SettingsRevision(pub i64);

/// The stored settings document as JSON, before `Settings::parse`.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsRow {
    pub revision: SettingsRevision,
    pub document: serde_json::Value,
}

/// The secrets a settings write changes in its own transaction: every secret of each `dropped`
/// kind is deleted first, then each `stored` secret is inserted or replaced.
#[derive(Debug, Clone, Copy)]
pub struct SecretWrites<'a> {
    pub dropped: &'a [SecretKind],
    pub stored: &'a [(SecretSlot, SealedSecret)],
}

/// The outcome of a conditional settings write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsWrite<D> {
    /// `dropped` holds what the repository hands back for the secrets the write deleted.
    Written {
        revision: SettingsRevision,
        dropped: Vec<D>,
    },
    /// Another writer changed the row since the caller read it. Nothing was written and no
    /// secret was deleted.
    Stale,
}

pub trait SettingsRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;
    /// What the repository hands back for a secret a settings write deleted, read by the delete
    /// itself, for a caller that acts on it after the commit. The store hands back each deleted
    /// Google refresh token, which `lifefs-google-accounts` revokes.
    type DroppedSecret: Send + 'static;

    /// The settings row, or `None` before the first write.
    fn settings_row(&self)
    -> impl Future<Output = Result<Option<SettingsRow>, Self::Error>> + Send;

    /// Writes the row when its revision still equals `expected`; `None` means no row exists yet.
    /// In the same transaction it deletes every secret of each kind in `secrets.dropped`,
    /// whatever its subject, and for a refresh token kind every Google account grant whose token
    /// that kind held, then stores each of `secrets.stored`. A stale write changes nothing.
    fn put_settings_row(
        &self,
        expected: Option<SettingsRevision>,
        document: serde_json::Value,
        secrets: SecretWrites<'_>,
    ) -> impl Future<Output = Result<SettingsWrite<Self::DroppedSecret>, Self::Error>> + Send;

    /// The sealed secret in `slot`, by `slot.kind()` and `slot.subject()`.
    fn sealed_secret(
        &self,
        slot: &SecretSlot,
    ) -> impl Future<Output = Result<Option<SealedSecret>, Self::Error>> + Send;

    /// Inserts or replaces the sealed secret in `slot`.
    fn put_sealed_secret(
        &self,
        slot: &SecretSlot,
        sealed: &SealedSecret,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Deletes every secret of `kind`, whatever its subject. No settings row is touched.
    fn delete_secrets(
        &self,
        kind: SecretKind,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}
