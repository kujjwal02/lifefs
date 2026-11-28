//! The server's typed settings and its sealed secrets.
//!
//! - `Settings` is the settings document. `Settings::parse` is the one entry: serde with
//!   `deny_unknown_fields`, then `validate`, with errors that name the field and what it accepts.
//!   Its `time_zone` is a `ServerZone`, checked against the zone database as it enters.
//! - `SettingsCommand` is every change a caller can ask for. Dropping a secret and queueing
//!   extractions are commands of their own, never side effects of a save.
//! - `ApiKey` names the keys the owner types in; callers learn only their `SecretState`.
//! - Secrets are sealed with XChaCha20-Poly1305 under a key file of mode 0600 (decision 28).
//! - `SettingsService` runs it all over a `SettingsRepository`, which the store implements.
//! - `DesktopSettings` is the per-Mac file: the theme, the notifications, the call language, the
//!   media retention, the server choice and the cached time zone (`CachedZone`).
//! - `McSettings` reads meeting-capture's settings file for `lifefs import mc`.

mod api_key;
mod cached_zone;
mod call_language;
mod command;
mod desktop;
mod document;
mod import_merge;
mod key_file;
mod mc_import;
mod media;
mod notes;
mod repository;
mod secret;
mod server_choice;
mod server_zone;
mod service;
mod validate;

use std::path::PathBuf;

pub use api_key::{ApiKey, SecretState};
pub use cached_zone::CachedZone;
pub use call_language::CallLanguage;
pub use command::{FieldChange, SettingsCommand};
pub use desktop::{Appearance, DesktopSettings};
pub use document::{
    DEFAULT_TIME_ZONE, DriveSettings, Effort, GoogleSettings, LlmProvider, LlmSettings, Settings,
    SlackSettings, TranscriptionProvider, TranscriptionSettings,
};
pub use import_merge::{FieldImport, SettingsField, SettingsImport};
pub use key_file::SecretKey;
pub use mc_import::{McDesktopSwitches, McGoogleAccounts, McSettings};
pub use media::{MediaRetention, MediaRetentionError, MediaSettings};
pub use notes::{DEFAULT_NOTES_FOLDER, NoteFileName, NotesSettings};
pub use repository::{
    SecretWrites, SettingsRepository, SettingsRevision, SettingsRow, SettingsWrite,
};
pub use secret::{SealedSecret, SecretKind, SecretSlot, SecretValue};
pub use server_choice::{ExtraUrlPart, RemoteServerUrl, RemoteUrlProblem, ServerChoice};
pub use server_zone::ServerZone;
pub use service::{Executed, SettingsService, WriteOutcome};

/// Every error names its input: a settings field, a key file path, or a secret kind. None carries
/// a secret value or an account email.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings field {field}: {reason}")]
    Invalid { field: String, reason: String },
    #[error("secrets key file {}: {reason}", .path.display())]
    KeyFile { path: PathBuf, reason: String },
    #[error(
        "secrets key file {shown} has mode {mode:04o}; it must be 0600. Run `chmod 600 {shown}`",
        shown = .path.display()
    )]
    KeyFileMode { path: PathBuf, mode: u32 },
    #[error("could not seal a {kind} secret: {reason}")]
    Seal { kind: SecretKind, reason: String },
    #[error(
        "a stored {kind} secret does not open with this key file: the key file is not the one that sealed it, or the row changed"
    )]
    Open { kind: SecretKind },
    #[error("the settings changed since they were read; read them again and retry")]
    StaleWrite,
    #[error("desktop settings file {}: {reason}", .path.display())]
    DesktopFile { path: PathBuf, reason: String },
    #[error("meeting-capture settings file {}: {reason}", .path.display())]
    McFile { path: PathBuf, reason: String },
    #[error("settings storage failed: {0}")]
    Repository(Box<dyn std::error::Error + Send + Sync>),
}

impl SettingsError {
    fn repository(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Repository(Box::new(error))
    }
}
