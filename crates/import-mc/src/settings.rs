//! mc's `settings.toml` (mc `pipeline::settings::file::SettingsFile`): one settings record
//! without secret values, merged field by field into the stored settings, and one secret record
//! per secret. Values never reach an error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::error::ImportError;
use crate::files;
use crate::records::{
    DriveConfig, ImportRecord, LlmConfig, LlmProvider, McEffort, MeetConfig, SecretKind,
    SecretRecord, SecretRef, SecretValue, SettingsRecord, SlackConfig, TranscriptionConfig,
    TranscriptionProvider,
};
use crate::sink::ImportSink;
use crate::writer::Writer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    vault_dir: Option<PathBuf>,
    my_name: Option<String>,
    /// Dropped by mc; old files may still hold it.
    #[serde(default, rename = "receiver_port")]
    _receiver_port: Option<IgnoredAny>,
    time_zone: Option<String>,
    #[serde(default)]
    google: GoogleSection,
    #[serde(default)]
    llm: LlmSection,
    #[serde(default)]
    transcription: TranscriptionSection,
    #[serde(default)]
    drive: DriveSection,
    #[serde(default)]
    slack: SlackConfig,
    #[serde(default)]
    meet: MeetConfig,
    /// mc's debug-mode end time. Device-local and short-lived, so not imported.
    #[serde(default, rename = "debug")]
    _debug: Option<IgnoredAny>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleSection {
    client_id: Option<String>,
    client_secret: Option<String>,
    #[serde(default)]
    accounts: Vec<String>,
    /// Keyed by account email.
    #[serde(default)]
    refresh_tokens: BTreeMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LlmSection {
    provider: Option<LlmProvider>,
    model: Option<String>,
    base_url: Option<String>,
    effort: Option<McEffort>,
    #[serde(default)]
    glossary: Vec<String>,
    claude_path: Option<String>,
    api_key: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionSection {
    provider: Option<TranscriptionProvider>,
    /// mc sends it to Deepgram; Wispr borrows the desktop app's token instead.
    api_key: Option<String>,
    model: Option<String>,
    language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct DriveSection {
    enabled: bool,
    account: Option<String>,
    refresh_token: Option<String>,
    root_folder: String,
}

impl Default for DriveSection {
    fn default() -> Self {
        Self {
            enabled: false,
            account: None,
            refresh_token: None,
            root_folder: "Meeting capture".to_owned(),
        }
    }
}

/// Imports the settings and secrets. Returns the vault folder the note paths live under.
pub(crate) async fn import_settings<S: ImportSink>(
    writer: &mut Writer<'_, S>,
    data_dir: &Path,
) -> Result<PathBuf, ImportError> {
    let text = files::read_text(&data_dir.join("settings.toml")).await?;
    let file = parse(&text)?;
    let vault_dir = match &file.vault_dir {
        Some(vault_dir) => vault_dir.clone(),
        None => directories::UserDirs::new()
            .ok_or(ImportError::Settings {
                reason: "has no vault_dir and the home folder is unknown".to_owned(),
            })?
            .home_dir()
            .join("knowledge"),
    };
    let secrets = secrets(&file);
    let settings = settings_record(file, &secrets);
    writer.write_settings(&settings).await?;
    writer
        .write(secrets.into_iter().map(ImportRecord::Secret).collect())
        .await?;
    Ok(vault_dir)
}

fn parse(text: &str) -> Result<SettingsFile, ImportError> {
    let table: toml::Table = toml::from_str(text).map_err(|error| {
        let line = error
            .span()
            .and_then(|span| text.get(..span.start))
            .map_or(0, |before| before.matches('\n').count() + 1);
        ImportError::Settings {
            reason: format!("is not valid TOML near line {line}"),
        }
    })?;
    serde_path_to_error::deserialize(toml::Value::Table(table)).map_err(|error| {
        ImportError::Settings {
            reason: format!("field {} does not match mc's settings schema", error.path()),
        }
    })
}

/// Every secret in the file, in a fixed order. Subjects are account emails or empty.
fn secrets(file: &SettingsFile) -> Vec<SecretRecord> {
    let secret = |kind, subject: &str, value: &String| SecretRecord {
        kind,
        subject: subject.to_owned(),
        value: SecretValue::new(value.clone()),
    };
    let google = &file.google;
    let mut secrets = Vec::new();
    secrets.extend(
        google
            .client_secret
            .iter()
            .map(|value| secret(SecretKind::GoogleClientSecret, "", value)),
    );
    secrets.extend(
        google
            .refresh_tokens
            .iter()
            .map(|(account, value)| secret(SecretKind::GoogleRefreshToken, account, value)),
    );
    let drive_account = file.drive.account.as_deref().unwrap_or_default();
    secrets.extend(
        file.drive
            .refresh_token
            .iter()
            .map(|value| secret(SecretKind::DriveRefreshToken, drive_account, value)),
    );
    secrets.extend(
        file.transcription
            .api_key
            .iter()
            .map(|value| secret(SecretKind::DeepgramApiKey, "", value)),
    );
    secrets.extend(
        file.llm
            .api_key
            .iter()
            .map(|value| secret(SecretKind::LlmApiKey, "", value)),
    );
    secrets
}

fn settings_record(file: SettingsFile, secrets: &[SecretRecord]) -> SettingsRecord {
    SettingsRecord {
        my_name: file.my_name,
        vault_dir: file
            .vault_dir
            .map(|path| path.to_string_lossy().into_owned()),
        time_zone: file.time_zone,
        google_client_id: file.google.client_id,
        google_accounts: file.google.accounts,
        llm: LlmConfig {
            provider: file.llm.provider,
            model: file.llm.model,
            base_url: file.llm.base_url,
            effort: file.llm.effort,
            glossary: file.llm.glossary,
            claude_path: file.llm.claude_path,
        },
        transcription: TranscriptionConfig {
            provider: file.transcription.provider,
            model: file.transcription.model,
            language: file.transcription.language,
        },
        drive: DriveConfig {
            enabled: file.drive.enabled,
            account: file.drive.account,
            root_folder: file.drive.root_folder,
        },
        slack: file.slack,
        meet: file.meet,
        secrets: secrets
            .iter()
            .map(|secret| SecretRef {
                kind: secret.kind,
                subject: secret.subject.clone(),
            })
            .collect(),
    }
}
