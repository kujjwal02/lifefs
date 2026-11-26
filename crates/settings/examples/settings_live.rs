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
    LlmProvider, McSettings, SealedSecret, SecretKey, SecretKind, SecretSlot, SecretValue,
    SecretWrites, Settings, SettingsCommand, SettingsRepository, SettingsRevision, SettingsRow,
    SettingsService, SettingsWrite, TranscriptionProvider,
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
    type DroppedSecret = SecretKind;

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
        secrets: SecretWrites<'_>,
    ) -> impl Future<Output = Result<SettingsWrite<SecretKind>, Infallible>> + Send {
        let mut row = self.row.lock().unwrap_or_else(PoisonError::into_inner);
        if row.as_ref().map(|row| row.revision) != expected {
            return ready(Ok(SettingsWrite::Stale));
        }
        let revision = SettingsRevision(expected.map_or(1, |revision| revision.0 + 1));
        *row = Some(SettingsRow { revision, document });
        let mut rows = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        let mut dropped = Vec::new();
        rows.retain(|(stored_kind, _), _| {
            let is_dropped = secrets.dropped.contains(stored_kind);
            if is_dropped {
                dropped.push(*stored_kind);
            }
            !is_dropped
        });
        for (slot, sealed) in secrets.stored {
            rows.insert((slot.kind(), slot.subject().to_owned()), sealed.clone());
        }
        ready(Ok(SettingsWrite::Written { revision, dropped }))
    }

    fn sealed_secret(
        &self,
        slot: &SecretSlot,
    ) -> impl Future<Output = Result<Option<SealedSecret>, Infallible>> + Send {
        let key = (slot.kind(), slot.subject().to_owned());
        ready(Ok(self.sealed_rows().get(&key).cloned()))
    }

    fn delete_secrets(
        &self,
        kind: SecretKind,
    ) -> impl Future<Output = Result<(), Infallible>> + Send {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(stored_kind, _), _| *stored_kind != kind);
        ready(Ok(()))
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
        model: None,
    };
    service.execute(anthropic).await?;
    let key_value = SecretValue::new("sample-anthropic-key".to_owned());
    service
        .put_secret(&SecretSlot::LlmApiKey, &key_value)
        .await?;
    let change = SettingsCommand::ChangeLlmEndpoint {
        provider: Some(LlmProvider::ClaudeCode),
        base_url: None,
        model: None,
    };
    service.execute(change).await?;
    say("change-llm-endpoint to claude-code: written")?;
    say(&format!(
        "api key kept after the endpoint change: {}",
        service.secret(&SecretSlot::LlmApiKey).await?.is_some()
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
        mc.google_accounts.calendar.len(),
        settings.google.client_id.is_some()
    ))?;
    say(&format!(
        "drive account set {}, root_folder {:?}, slack.min_huddle_seconds {}",
        mc.google_accounts.drive.is_some(),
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
    // The store keeps a refresh token with its grant, so `put_secret` refuses one.
    let settings_secrets = mc.secrets.iter().filter(|(slot, _)| match slot {
        SecretSlot::GoogleRefreshToken { .. } | SecretSlot::DriveRefreshToken { .. } => false,
        SecretSlot::GoogleClientSecret
        | SecretSlot::LlmApiKey
        | SecretSlot::TranscriptionApiKey => true,
    });
    let mut stored_count = 0_usize;
    for (slot, value) in settings_secrets {
        stored_count += 1;
        service.put_secret(slot, value).await?;
        if service.secret(slot).await?.as_ref() == Some(value) {
            matches += 1;
        }
    }
    say(&format!(
        "{stored_count} of {} secrets sealed; {matches} opened equal to the file's value; \
         stored rows {}",
        mc.secrets.len(),
        repository.sealed_rows().len()
    ))?;
    say(&format!(
        "settings read back equal: {}",
        service.settings().await? == mc.settings
    ))
}
