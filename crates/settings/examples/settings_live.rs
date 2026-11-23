//! Live checks for lifefs-settings, over an in-memory repository. Prints kinds, counts and
//! lengths, never a secret value or an account email.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{Future, ready};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use clap::{Parser, Subcommand};
use lifefs_settings::{
    FieldImport, LlmProvider, McSettings, SealedSecret, SecretKey, SecretKind, SecretSlot,
    SecretValue, Settings, SettingsCommand, SettingsField, SettingsRepository, SettingsRevision,
    SettingsRow, SettingsService, SettingsWrite, TranscriptionProvider,
};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    check: Check,
}

#[derive(Subcommand)]
enum Check {
    /// Write a new key file with mode 0600.
    KeyCreate { path: PathBuf },
    /// Load a key file; a mode other than 0600 is refused.
    KeyLoad { path: PathBuf },
    /// Seal and open a sample secret; show a fresh nonce per seal and a refused moved row.
    RoundTrip { key: PathBuf },
    /// Parse and validate a settings document from a JSON file.
    Validate { document: PathBuf },
    /// Show that provider changes and queued extractions are commands with named effects.
    Commands { key: PathBuf },
    /// Read meeting-capture's settings file; with --key, import it and open every secret again.
    Mc {
        settings_toml: PathBuf,
        #[arg(long)]
        key: Option<PathBuf>,
    },
}

#[derive(Default)]
struct MemoryRepository {
    row: Mutex<Option<SettingsRow>>,
    secrets: Mutex<BTreeMap<(SecretKind, String), SealedSecret>>,
}

impl MemoryRepository {
    fn sealed_rows(&self) -> BTreeMap<(SecretKind, String), SealedSecret> {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn replace_sealed(&self, slot: &SecretSlot, sealed: SealedSecret) {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((slot.kind(), slot.subject().to_owned()), sealed);
    }
}

// The memory store answers at once, so each method returns a ready future.
impl SettingsRepository for &MemoryRepository {
    type Error = Infallible;

    fn settings_row(&self) -> impl Future<Output = Result<Option<SettingsRow>, Infallible>> + Send {
        ready(Ok(self
            .row
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()))
    }

    fn put_settings_row(
        &self,
        expected: Option<SettingsRevision>,
        document: serde_json::Value,
        set_fields: &[&str],
        dropped_secrets: &[SecretKind],
    ) -> impl Future<Output = Result<SettingsWrite, Infallible>> + Send {
        let mut row = self.row.lock().unwrap_or_else(PoisonError::into_inner);
        if row.as_ref().map(|row| row.revision) != expected {
            return ready(Ok(SettingsWrite::Stale));
        }
        let revision = SettingsRevision(expected.map_or(1, |revision| revision.0 + 1));
        *row = Some(SettingsRow {
            revision,
            document,
            set_fields: set_fields.iter().map(ToString::to_string).collect(),
        });
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(stored_kind, _), _| !dropped_secrets.contains(stored_kind));
        ready(Ok(SettingsWrite::Written(revision)))
    }

    fn sealed_secret(
        &self,
        slot: &SecretSlot,
    ) -> impl Future<Output = Result<Option<SealedSecret>, Infallible>> + Send {
        let key = (slot.kind(), slot.subject().to_owned());
        ready(Ok(self.sealed_rows().get(&key).cloned()))
    }

    fn put_sealed_secret(
        &self,
        slot: &SecretSlot,
        sealed: &SealedSecret,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        self.replace_sealed(slot, sealed.clone());
        ready(Ok(()))
    }
}

fn say(line: &str) -> anyhow::Result<()> {
    writeln!(std::io::stdout(), "{line}")?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().check {
        Check::KeyCreate { path } => {
            SecretKey::create_file(&path)?;
            say(&format!("created key file {}", path.display()))
        }
        Check::KeyLoad { path } => match SecretKey::load(&path) {
            Ok(_) => say(&format!("loaded key file {}", path.display())),
            Err(error) => say(&format!("refused: {error}")),
        },
        Check::RoundTrip { key } => round_trip(SecretKey::load(&key)?).await,
        Check::Validate { document } => {
            let text = std::fs::read_to_string(&document)?;
            match Settings::parse(serde_json::from_str(&text)?) {
                Ok(_) => say("valid"),
                Err(error) => say(&format!("rejected: {error}")),
            }
        }
        Check::Commands { key } => commands(SecretKey::load(&key)?).await,
        Check::Mc { settings_toml, key } => {
            let mc = McSettings::read(&settings_toml)?;
            describe_mc(&mc)?;
            match key {
                Some(key) => import_mc(SecretKey::load(&key)?, mc).await,
                None => Ok(()),
            }
        }
    }
}

async fn round_trip(key: SecretKey) -> anyhow::Result<()> {
    let repository = MemoryRepository::default();
    let service = SettingsService::new(&repository, key);
    let sample = SecretValue::new("sample-value-for-the-live-test".to_owned());
    let first = SecretSlot::LlmApiKey;
    let second = SecretSlot::TranscriptionApiKey;
    service.put_secret(&first, &sample).await?;
    service.put_secret(&second, &sample).await?;
    let rows = repository.sealed_rows();
    for ((kind, _), sealed) in &rows {
        say(&format!(
            "{kind}: nonce {} bytes, ciphertext {} bytes, ciphertext contains the clear text: {}",
            sealed.nonce.len(),
            sealed.ciphertext.len(),
            sealed
                .ciphertext
                .windows(sample.expose().len())
                .any(|window| window == sample.expose().as_bytes())
        ))?;
    }
    let nonces: Vec<_> = rows.values().map(|sealed| sealed.nonce.clone()).collect();
    say(&format!(
        "the two nonces differ: {}",
        nonces.first() != nonces.last()
    ))?;
    let opened = service.secret(&first).await?;
    say(&format!(
        "opened equals input: {}",
        opened.as_ref() == Some(&sample)
    ))?;
    let again = service.put_secret(&first, &sample).await?;
    say(&format!("storing the same value again: {again:?}"))?;
    let moved = rows.get(&(second.kind(), String::new())).cloned();
    if let Some(moved) = moved {
        repository.replace_sealed(&first, moved);
    }
    match service.secret(&first).await {
        Ok(_) => say("a row moved to another slot opened: wrong")?,
        Err(error) => say(&format!("a row moved to another slot is refused: {error}"))?,
    }
    let replaced = service.put_secret(&first, &sample).await?;
    say(&format!(
        "entering the secret again: {replaced:?}; opens equal: {}",
        service.secret(&first).await?.as_ref() == Some(&sample)
    ))
}

async fn commands(key: SecretKey) -> anyhow::Result<()> {
    let repository = MemoryRepository::default();
    let service = SettingsService::new(&repository, key);
    let anthropic = SettingsCommand::ChangeLlmEndpoint {
        provider: Some(LlmProvider::Anthropic),
        base_url: None,
    };
    say(&format!(
        "queue with no provider: {:?}",
        service
            .execute(SettingsCommand::QueueMissingExtractions)
            .await
            .map_err(|error| error.to_string())
    ))?;
    service.execute(anthropic).await?;
    let key_value = SecretValue::new("sample-anthropic-key".to_owned());
    service
        .put_secret(&SecretSlot::LlmApiKey, &key_value)
        .await?;
    let mut edited = service.settings().await?;
    edited.llm.provider = Some(LlmProvider::ClaudeCode);
    say(&format!(
        "save that changes llm.provider: {:?}",
        service
            .execute(SettingsCommand::Save(Box::new(edited)))
            .await
            .map_err(|error| error.to_string())
    ))?;
    say(&format!(
        "api key kept after the refused save: {}",
        service.secret(&SecretSlot::LlmApiKey).await?.is_some()
    ))?;
    let change = SettingsCommand::ChangeLlmEndpoint {
        provider: Some(LlmProvider::ClaudeCode),
        base_url: None,
    };
    say(&format!(
        "change-llm-endpoint to claude-code: follow-ups {:?}",
        service.execute(change).await?
    ))?;
    say(&format!(
        "api key kept after the endpoint change: {}",
        service.secret(&SecretSlot::LlmApiKey).await?.is_some()
    ))?;
    say(&format!(
        "queue with a provider: follow-ups {:?}",
        service
            .execute(SettingsCommand::QueueMissingExtractions)
            .await?
    ))
}

fn describe_mc(mc: &McSettings) -> anyhow::Result<()> {
    let settings = &mc.settings;
    say("mc settings mapped and valid")?;
    say(&format!(
        "llm.provider {:?}, transcription.provider {:?}, google accounts {}, google.client_id set {}",
        settings.llm.provider.map(LlmProvider::as_str),
        settings
            .transcription
            .provider
            .map(TranscriptionProvider::as_str),
        settings.google.accounts.len(),
        settings.google.client_id.is_some()
    ))?;
    say(&format!(
        "drive account set {}, root_folder {:?}, slack.min_huddle_seconds {}",
        settings.drive.account.is_some(),
        settings.drive.root_folder,
        settings.slack.min_huddle_seconds
    ))?;
    say(&format!(
        "desktop switches for phase 2: {:?}",
        mc.desktop_switches
    ))?;
    let mut kinds = BTreeMap::<SecretKind, usize>::new();
    for (slot, _) in &mc.secrets {
        *kinds.entry(slot.kind()).or_default() += 1;
    }
    say(&format!("secrets by kind: {kinds:?}"))
}

async fn import_mc(key: SecretKey, mc: McSettings) -> anyhow::Result<()> {
    let repository = MemoryRepository::default();
    let service = SettingsService::new(&repository, key);
    say(&format!(
        "settings import: {:?}",
        service.import(&mc.settings).await?
    ))?;
    say(&format!(
        "settings import again: {:?}",
        service.import(&mc.settings).await?
    ))?;
    let mut matches = 0_usize;
    for (slot, value) in &mc.secrets {
        service.put_secret(slot, value).await?;
        if service.secret(slot).await?.as_ref() == Some(value) {
            matches += 1;
        }
    }
    say(&format!(
        "{} secrets sealed; {matches} opened equal to the file's value; stored rows {}",
        mc.secrets.len(),
        repository.sealed_rows().len()
    ))?;
    say(&format!(
        "settings read back equal: {}",
        service.settings().await? == mc.settings
    ))?;
    owner_keeps_default(&service, &mc.settings).await
}

/// The owner changes `slack.min_huddle_seconds` and sets it back to its default, so a lifefs
/// command wrote it: an import keeps it even though it holds the default.
async fn owner_keeps_default(
    service: &SettingsService<&MemoryRepository>,
    imported: &Settings,
) -> anyhow::Result<()> {
    let default_seconds = Settings::default().slack.min_huddle_seconds;
    for seconds in [default_seconds + 1, default_seconds] {
        let mut next = service.settings().await?;
        next.slack.min_huddle_seconds = seconds;
        service
            .execute(SettingsCommand::Save(Box::new(next)))
            .await?;
    }
    let merge = service.import(imported).await?;
    say(&format!(
        "owner set slack.min_huddle_seconds back to {default_seconds}, mc has {}; import keeps: {:?}, fills: {:?}",
        imported.slack.min_huddle_seconds,
        merge
            .fields(FieldImport::Kept)
            .map(SettingsField::as_str)
            .collect::<Vec<_>>(),
        merge
            .fields(FieldImport::Filled)
            .map(SettingsField::as_str)
            .collect::<Vec<_>>(),
    ))
}
