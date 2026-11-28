//! meeting-capture's `settings.toml` (mc `crates/pipeline/src/settings/file.rs` at `9ea7e3a`),
//! split into lifefs settings, secrets, and the desktop switches phase 2 takes.
//! The file types mirror mc's with `deny_unknown_fields`, so a key lifefs does not map fails the
//! read instead of being dropped.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::document::{
    DriveSettings, Effort, GoogleSettings, LlmProvider, LlmSettings, Settings, SlackSettings,
    TranscriptionProvider, TranscriptionSettings,
};
use crate::media::MediaSettings;
use crate::notes::NotesSettings;
use crate::secret::{SecretSlot, SecretValue};
use crate::{ServerZone, SettingsError};

/// mc's settings, mapped.
pub struct McSettings {
    pub settings: Settings,
    /// Every secret the file held, in slot order.
    pub secrets: Vec<(SecretSlot, SecretValue)>,
    pub desktop_switches: McDesktopSwitches,
    /// The Google accounts mc signed in. lifefs keeps them in the store, not in `settings`.
    pub google_accounts: McGoogleAccounts,
}

/// mc's Google accounts: its calendar accounts in tie-break order, and its Drive account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McGoogleAccounts {
    pub calendar: Vec<String>,
    pub drive: Option<String>,
}

/// Switches the desktop app reads. lifefs keeps them in desktop settings, which arrive in phase 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McDesktopSwitches {
    pub slack_read_captions: bool,
    pub slack_auto_start_captions: bool,
    pub meet_hide_captions: bool,
}

// No `Debug` on the file types: they hold secrets in clear text.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McFile {
    // mc's vault folder. lifefs keeps its notes apart from mc's (decision 99); the importer reads
    // the folder from mc's file itself, to find the transcripts.
    #[serde(default, rename = "vault_dir")]
    _vault_dir: Option<serde::de::IgnoredAny>,
    my_name: Option<String>,
    // Files from older mc versions have it; mc read and dropped it.
    #[serde(default, rename = "receiver_port")]
    _receiver_port: Option<serde::de::IgnoredAny>,
    time_zone: Option<ServerZone>,
    #[serde(default)]
    google: McGoogle,
    #[serde(default)]
    llm: McLlm,
    #[serde(default)]
    transcription: McTranscription,
    #[serde(default)]
    drive: McDrive,
    #[serde(default)]
    slack: McSlack,
    #[serde(default)]
    meet: McMeet,
    // mc's tray debug toggle. lifefs debug mode belongs to telemetry, so the import drops it.
    #[serde(default, rename = "debug")]
    _debug: Option<serde::de::IgnoredAny>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct McGoogle {
    client_id: Option<String>,
    client_secret: Option<String>,
    #[serde(default)]
    accounts: Vec<String>,
    #[serde(default)]
    refresh_tokens: BTreeMap<String, String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct McLlm {
    provider: Option<LlmProvider>,
    model: Option<String>,
    base_url: Option<String>,
    effort: Option<Effort>,
    #[serde(default)]
    glossary: Vec<String>,
    claude_path: Option<PathBuf>,
    api_key: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct McTranscription {
    provider: Option<TranscriptionProvider>,
    api_key: Option<String>,
    model: Option<String>,
    language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct McDrive {
    // mc's switch for its own uploads. It is no consent for lifefs, so it is read and dropped.
    enabled: bool,
    account: Option<String>,
    refresh_token: Option<String>,
    root_folder: String,
}

impl Default for McDrive {
    fn default() -> Self {
        let drive = DriveSettings::default();
        Self {
            enabled: false,
            account: None,
            refresh_token: None,
            root_folder: drive.root_folder,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct McSlack {
    read_captions: bool,
    auto_start_captions: bool,
    min_huddle_seconds: u32,
}

impl Default for McSlack {
    fn default() -> Self {
        Self {
            read_captions: true,
            auto_start_captions: true,
            min_huddle_seconds: SlackSettings::default().min_huddle_seconds,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
struct McMeet {
    hide_captions: bool,
}

impl Default for McMeet {
    fn default() -> Self {
        Self {
            hide_captions: true,
        }
    }
}

impl McSettings {
    /// Reads and maps mc's settings file. Opens it read-only and never writes under mc's folder.
    ///
    /// # Errors
    ///
    /// `SettingsError::McFile` naming the path and a line and column, never the line's text, which
    /// can hold a secret. `SettingsError::Invalid` naming the field the mapped settings fail on.
    pub fn read(path: &Path) -> Result<Self, SettingsError> {
        let text = std::fs::read_to_string(path).map_err(|error| SettingsError::McFile {
            path: PathBuf::from(path),
            reason: error.to_string(),
        })?;
        let file: McFile = toml::from_str(&text).map_err(|error| SettingsError::McFile {
            path: PathBuf::from(path),
            reason: parse_error_position(&text, &error),
        })?;
        file.split()
    }
}

// Line and column are 1-based, the column in characters, as editors count them. The toml error's
// Display quotes the source line, so only its message and position are kept.
fn parse_error_position(text: &str, error: &toml::de::Error) -> String {
    let offset = error.span().map_or(0, |span| span.start.min(text.len()));
    let before = text.get(..offset).unwrap_or_default();
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let column = before.get(line_start..).unwrap_or_default().chars().count() + 1;
    format!(
        "line {}, column {column}: {}",
        before.matches('\n').count() + 1,
        error.message().trim_end()
    )
}

impl McFile {
    fn split(mut self) -> Result<McSettings, SettingsError> {
        if self.llm.claude_path.is_some() {
            return Err(SettingsError::Invalid {
                field: "llm.claude_path".to_owned(),
                reason: "lifefs finds claude through the login shell PATH; remove it".to_owned(),
            });
        }
        let mut secrets = self.take_secrets()?;
        let settings = Settings {
            my_name: self.my_name,
            time_zone: self.time_zone,
            notes: NotesSettings::default(),
            google: GoogleSettings {
                client_id: self.google.client_id,
            },
            llm: LlmSettings {
                provider: self.llm.provider,
                model: self.llm.model,
                base_url: self.llm.base_url,
                effort: self.llm.effort,
                // mc has no Claude Code profile setting.
                claude_config_dir: None,
                glossary: self.llm.glossary,
            },
            transcription: TranscriptionSettings {
                provider: self.transcription.provider,
                model: self.transcription.model,
                language: self.transcription.language,
            },
            drive: DriveSettings {
                root_folder: self.drive.root_folder,
            },
            slack: SlackSettings {
                min_huddle_seconds: self.slack.min_huddle_seconds,
            },
            // meeting-capture has no purge switch: an import leaves the purge off.
            // The Drive copy is no setting, and an import never turns it on: mc's `drive.enabled` is not consent for lifefs to upload.
            media: MediaSettings::default(),
        };
        settings.validate()?;
        secrets.sort_by(|(left, _), (right, _)| left.cmp(right));
        Ok(McSettings {
            settings,
            secrets,
            desktop_switches: McDesktopSwitches {
                slack_read_captions: self.slack.read_captions,
                slack_auto_start_captions: self.slack.auto_start_captions,
                meet_hide_captions: self.meet.hide_captions,
            },
            google_accounts: McGoogleAccounts {
                calendar: self.google.accounts,
                drive: self.drive.account,
            },
        })
    }

    // Moves every secret out of the file, so the rest maps to `Settings` by plain moves.
    fn take_secrets(&mut self) -> Result<Vec<(SecretSlot, SecretValue)>, SettingsError> {
        let mut secrets = Vec::new();
        let mut keep = |slot: SecretSlot, value: Option<String>| {
            if let Some(value) = value {
                secrets.push((slot, SecretValue::new(value)));
            }
        };
        keep(
            SecretSlot::GoogleClientSecret,
            self.google.client_secret.take(),
        );
        for (account, token) in std::mem::take(&mut self.google.refresh_tokens) {
            keep(SecretSlot::GoogleRefreshToken { account }, Some(token));
        }
        keep(SecretSlot::LlmApiKey, self.llm.api_key.take());
        keep(
            SecretSlot::TranscriptionApiKey,
            self.transcription.api_key.take(),
        );
        match (&self.drive.account, self.drive.refresh_token.take()) {
            (Some(account), token) => keep(
                SecretSlot::DriveRefreshToken {
                    account: account.clone(),
                },
                token,
            ),
            (None, Some(_)) => {
                return Err(SettingsError::Invalid {
                    field: "drive.refresh_token".to_owned(),
                    reason: "set without drive.account; sign in to Drive again after import"
                        .to_owned(),
                });
            }
            (None, None) => {}
        }
        Ok(secrets)
    }
}
