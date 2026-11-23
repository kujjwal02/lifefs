//! Live check of the settings repository on a dev database. Usage:
//! `settings_store_live <key-dir>` with `DATABASE_URL` set. It writes two key files into a new
//! folder under `<key-dir>`, overwrites the settings row and the `llm_api_key` secret (a stale
//! save that drops the key must keep it), and prints
//! revisions, outcomes and lengths, never a secret value.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use lifefs_settings::{
    SecretKey, SecretKind, SecretSlot, SecretValue, SettingsCommand, SettingsError,
    SettingsRepository, SettingsService,
};
use lifefs_store::Store;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let database_url = std::env::var("DATABASE_URL")?;
    let key_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("usage: settings_store_live <key-dir>"))?;
    let run_dir = key_dir.join(format!("run-{}", Timestamp::now().as_millisecond()));
    std::fs::create_dir_all(&run_dir)?;
    let store = Store::connect(&database_url).await?;
    store.migrate().await?;
    stale_save(&store, &run_dir.join("first.key")).await?;
    secret_round_trip(&store, &run_dir).await
}

async fn stale_save(store: &Store, key_path: &Path) -> anyhow::Result<()> {
    let service = SettingsService::new(store.clone(), new_key(key_path)?);
    let read_revision = store.settings_row().await?.map(|row| row.revision);
    say(&format!("revision before save: {read_revision:?}"))?;
    let mut next = service.settings().await?;
    next.my_name = Some(format!("live {}", Timestamp::now().as_millisecond()));
    service
        .execute(SettingsCommand::Save(Box::new(next)))
        .await?;
    let saved = store.settings_row().await?;
    let saved_revision = saved.as_ref().map(|row| row.revision);
    say(&format!("revision after save: {saved_revision:?}"))?;
    // The raw writes below keep the markers the save stored.
    let set_fields = saved.map(|row| row.set_fields).unwrap_or_default();
    say(&format!("set fields after save: {set_fields:?}"))?;
    let set_fields: Vec<&str> = set_fields.iter().map(String::as_str).collect();
    let document = serde_json::to_value(service.settings().await?)?;
    let llm_key = SecretSlot::LlmApiKey;
    service
        .put_secret(&llm_key, &SecretValue::new("sk-stale-check".to_owned()))
        .await?;
    let stale = store
        .put_settings_row(
            read_revision,
            document.clone(),
            &set_fields,
            &[SecretKind::LlmApiKey],
        )
        .await?;
    say(&format!(
        "save naming {read_revision:?} and dropping llm_api_key: {stale:?}"
    ))?;
    let after_stale = store.settings_row().await?.map(|row| row.revision);
    say(&format!("revision after stale save: {after_stale:?}"))?;
    say(&format!(
        "llm_api_key after stale save: {}",
        outcome(service.secret(&llm_key).await)
    ))?;
    let current = store
        .put_settings_row(after_stale, document, &set_fields, &[SecretKind::LlmApiKey])
        .await?;
    say(&format!(
        "save naming {after_stale:?} and dropping llm_api_key: {current:?}"
    ))?;
    say(&format!(
        "llm_api_key after current save: {}",
        outcome(service.secret(&llm_key).await)
    ))
}

async fn secret_round_trip(store: &Store, run_dir: &Path) -> anyhow::Result<()> {
    let slot = SecretSlot::LlmApiKey;
    let value = SecretValue::new(format!("sk-live-{}", Timestamp::now().as_millisecond()));
    let first = SettingsService::new(store.clone(), new_key(&run_dir.join("first.key"))?);
    say(&format!(
        "put under first key: {:?}",
        first.put_secret(&slot, &value).await?
    ))?;
    say(&format!(
        "put same value again: {:?}",
        first.put_secret(&slot, &value).await?
    ))?;
    let opened = first.secret(&slot).await?;
    say(&format!(
        "opened under first key: {opened:?}, equal: {}",
        opened.as_ref() == Some(&value)
    ))?;
    let sealed_first = store.sealed_secret(&slot).await?;
    say(&format!(
        "sealed lengths: {:?}",
        sealed_first
            .as_ref()
            .map(|s| (s.nonce.len(), s.ciphertext.len()))
    ))?;

    let second = SettingsService::new(store.clone(), new_key(&run_dir.join("second.key"))?);
    say(&format!(
        "open under second key: {}",
        outcome(second.secret(&slot).await)
    ))?;
    let reentered = SecretValue::new(format!("sk-again-{}", Timestamp::now().as_millisecond()));
    say(&format!(
        "re-enter under second key: {:?}",
        second.put_secret(&slot, &reentered).await?
    ))?;
    let reopened = second.secret(&slot).await?;
    say(&format!(
        "opens under second key, equal: {}",
        reopened.as_ref() == Some(&reentered)
    ))?;
    let sealed_second = store.sealed_secret(&slot).await?;
    say(&format!("row replaced: {}", sealed_first != sealed_second))?;
    say(&format!(
        "open under first key now: {}",
        outcome(first.secret(&slot).await)
    ))
}

fn new_key(path: &Path) -> anyhow::Result<SecretKey> {
    if !path.exists() {
        SecretKey::create_file(path)?;
    }
    Ok(SecretKey::load(path)?)
}

// Names the outcome only, so no opened value reaches the output.
fn outcome(opened: Result<Option<SecretValue>, SettingsError>) -> String {
    match opened {
        Ok(Some(_)) => "opened".to_owned(),
        Ok(None) => "no row".to_owned(),
        Err(error) => format!("refused: {error}"),
    }
}

fn say(line: &str) -> anyhow::Result<()> {
    writeln!(std::io::stdout().lock(), "{line}")?;
    Ok(())
}
