//! What the settings need from storage. `lifefs-store` implements it over Postgres and owns the
//! SQL; this crate never sees a connection.

use std::future::Future;

use crate::secret::{SealedSecret, SecretKind, SecretSlot};

/// The revision of the one settings row. Every write raises it by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SettingsRevision(pub i64);

/// The stored settings document as JSON, before `Settings::parse`, and its set markers: the
/// `SettingsField` names a lifefs settings command wrote, before they are parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsRow {
    pub revision: SettingsRevision,
    pub document: serde_json::Value,
    pub set_fields: Vec<String>,
}

/// The outcome of a conditional settings write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsWrite {
    Written(SettingsRevision),
    /// Another writer changed the row since the caller read it. Nothing was written and no
    /// secret was deleted.
    Stale,
}

pub trait SettingsRepository: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    /// The settings row, or `None` before the first write.
    fn settings_row(&self)
    -> impl Future<Output = Result<Option<SettingsRow>, Self::Error>> + Send;

    /// Writes the row, document and set markers, when its revision still equals `expected`;
    /// `None` means no row exists yet. In the same transaction it deletes every secret of each
    /// kind in `dropped_secrets`, whatever its subject. A stale write deletes nothing.
    fn put_settings_row(
        &self,
        expected: Option<SettingsRevision>,
        document: serde_json::Value,
        set_fields: &[&str],
        dropped_secrets: &[SecretKind],
    ) -> impl Future<Output = Result<SettingsWrite, Self::Error>> + Send;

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
}
