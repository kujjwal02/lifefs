//! mc's settings and secrets, mapped to `lifefs-settings` and written through its service, which
//! validates the settings and seals each secret. mc's settings fill only the fields lifefs has
//! not set (decision 100). A secret that differs from the stored one fails the import.

use lifefs_import_mc::records::{
    LlmProvider as McLlmProvider, McEffort, SecretKind as McSecretKind, SecretRecord, SecretRef,
    SettingsRecord, TranscriptionProvider as McTranscriptionProvider,
};
use lifefs_settings::{
    DriveSettings, Effort, GoogleSettings, LlmProvider, LlmSettings, NotesSettings, SecretSlot,
    SecretValue, ServerZone, Settings, SettingsImport, SettingsService, SlackSettings,
    TranscriptionProvider, TranscriptionSettings,
};

use lifefs_core::GrantToken;
use lifefs_store::{Error, Result, Store};

/// The settings document, then mc's Google accounts, which lifefs keeps in the store, then that
/// meeting-capture holds a grant under its client id for each account it kept a refresh token
/// for. Google revokes a grant, one account under one client, so a revoke of the imported token
/// would end meeting-capture's access too.
pub(super) async fn write_settings(
    store: &Store,
    service: &SettingsService<Store>,
    record: &SettingsRecord,
) -> Result<SettingsImport> {
    let merge = service.import(&settings_document(record)?).await?;
    store
        .import_google_accounts(&record.google_accounts, record.drive.account.as_deref())
        .await?;
    // With no client id, mc kept no grant lifefs can name.
    if let Some(client_id) = &record.google_client_id {
        let shared = shared_grant_accounts(&record.secrets);
        store
            .record_meeting_capture_grants(&shared, client_id)
            .await?;
    }
    Ok(merge)
}

/// The accounts mc kept a refresh token for.
fn shared_grant_accounts(secrets: &[SecretRef]) -> Vec<String> {
    secrets
        .iter()
        .filter(|secret| match secret.kind {
            McSecretKind::GoogleRefreshToken | McSecretKind::DriveRefreshToken => true,
            McSecretKind::GoogleClientSecret
            | McSecretKind::DeepgramApiKey
            | McSecretKind::LlmApiKey => false,
        })
        .map(|secret| secret.subject.clone())
        .collect()
}

/// The secret, and for a refresh token the grant that names it. The settings come first, so the
/// token's account and the record that meeting-capture shares its grant are stored by now.
pub(super) async fn write_secret(
    store: &Store,
    service: &SettingsService<Store>,
    record: &SecretRecord,
) -> Result<()> {
    let slot = secret_slot(record)?;
    let value = secret_value(record);
    let is_stored = match service.secret(&slot).await? {
        Some(stored) if stored == value => true,
        Some(_) => return Err(Error::ImportedSecretConflict { kind: slot.kind() }),
        None => false,
    };
    let token = match &slot {
        SecretSlot::GoogleRefreshToken { .. } => GrantToken::Account,
        SecretSlot::DriveRefreshToken { .. } => GrantToken::SplitDrive,
        SecretSlot::GoogleClientSecret
        | SecretSlot::LlmApiKey
        | SecretSlot::TranscriptionApiKey => {
            if !is_stored {
                service.put_secret(&slot, &value).await?;
            }
            return Ok(());
        }
    };
    // A token stored already stays as it is; its grant is still added when missing.
    let sealed = service.seal(&slot, &value)?;
    store
        .import_google_token(token, slot.subject(), &sealed)
        .await
}

pub(super) fn secret_value(record: &SecretRecord) -> SecretValue {
    SecretValue::new(record.value.expose().to_owned())
}

/// mc's Deepgram key is lifefs's transcription key: Deepgram is the one transcription provider.
pub(super) fn secret_slot(record: &SecretRecord) -> Result<SecretSlot> {
    let account = || record.subject.clone();
    let slot = match record.kind {
        McSecretKind::GoogleClientSecret => SecretSlot::GoogleClientSecret,
        McSecretKind::GoogleRefreshToken => SecretSlot::GoogleRefreshToken { account: account() },
        McSecretKind::DriveRefreshToken => SecretSlot::DriveRefreshToken { account: account() },
        McSecretKind::DeepgramApiKey => SecretSlot::TranscriptionApiKey,
        McSecretKind::LlmApiKey => SecretSlot::LlmApiKey,
    };
    if slot.subject() == record.subject {
        Ok(slot)
    } else {
        Err(Error::Invalid {
            field: "secret subject",
            reason: "set for a secret kind that has one value",
        })
    }
}

fn settings_document(record: &SettingsRecord) -> Result<Settings> {
    if record.llm.claude_path.is_some() {
        return Err(Error::Invalid {
            field: "llm.claude_path",
            reason: "lifefs finds claude through the login shell PATH; remove it",
        });
    }
    Ok(Settings {
        my_name: record.my_name.clone(),
        time_zone: record
            .time_zone
            .as_deref()
            .map(|name| ServerZone::parse("time_zone", name))
            .transpose()
            .map_err(|_| Error::Invalid {
                field: "time_zone",
                reason: "is not an IANA time zone this build knows",
            })?,
        notes: NotesSettings::default(),
        google: GoogleSettings {
            client_id: record.google_client_id.clone(),
        },
        llm: LlmSettings {
            provider: record.llm.provider.map(llm_provider),
            model: record.llm.model.clone(),
            base_url: record.llm.base_url.clone(),
            effort: record.llm.effort.map(effort),
            // mc has no Claude Code profile setting.
            claude_config_dir: None,
            glossary: record.llm.glossary.clone(),
        },
        transcription: TranscriptionSettings {
            provider: record
                .transcription
                .provider
                .map(transcription_provider)
                .transpose()?,
            model: record.transcription.model.clone(),
            language: record.transcription.language.clone(),
        },
        drive: DriveSettings {
            root_folder: record.drive.root_folder.clone(),
        },
        slack: SlackSettings {
            min_huddle_seconds: record.slack.min_huddle_seconds,
        },
        // An mc record holds no consent for lifefs to upload media, and the Drive copy is no setting.
        // meeting-capture has no purge switch: an import leaves the purge off.
        media: lifefs_settings::MediaSettings::default(),
    })
}

const fn llm_provider(provider: McLlmProvider) -> LlmProvider {
    match provider {
        McLlmProvider::Anthropic => LlmProvider::Anthropic,
        McLlmProvider::OpenaiCompatible => LlmProvider::OpenaiCompatible,
        McLlmProvider::ClaudeCode => LlmProvider::ClaudeCode,
    }
}

const fn effort(effort: McEffort) -> Effort {
    match effort {
        McEffort::Low => Effort::Low,
        McEffort::Medium => Effort::Medium,
        McEffort::High => Effort::High,
    }
}

const fn transcription_provider(
    provider: McTranscriptionProvider,
) -> Result<TranscriptionProvider> {
    match provider {
        McTranscriptionProvider::Deepgram => Ok(TranscriptionProvider::Deepgram),
        McTranscriptionProvider::Wispr => Err(Error::Invalid {
            field: "transcription.provider",
            reason: "wispr has no lifefs provider; valid options: deepgram or local",
        }),
    }
}
