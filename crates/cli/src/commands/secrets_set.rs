//! `lifefs secrets set <name> --stdin --secrets-key <file>`: store the Google OAuth client or an
//! API key. The value comes from stdin only, never from argv, and is never printed.

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context as _;
use lifefs_google_accounts::{ClientChangeRevoke, ClientWrite, GoogleAccounts, RevokeOutcome};
use lifefs_settings::{ApiKey, SecretKey, SecretSlot, SecretValue, SettingsService};
use lifefs_store::Store;

use crate::registry::{Context, RunCommand};

/// The longest value accepted from stdin. A client id, secret or API key is under 200 bytes.
const MAX_VALUE_BYTES: u64 = 4096;

#[derive(clap::Args)]
pub(crate) struct SecretsSet {
    name: CredentialName,
    /// Read the value from stdin. Required, so a value never lands in argv or shell history.
    #[arg(long, required = true)]
    stdin: bool,
    /// The key file that seals secrets: the server config's `secrets_key_path`.
    #[arg(long)]
    secrets_key: PathBuf,
}

/// What `secrets set` stores. The client id is a setting, not a secret, but it travels with the
/// secret, so both go through this one path.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CredentialName {
    /// The "Desktop app" OAuth client id, into settings `google.client_id`. A new id drops the
    /// stored client secret and every Google refresh token, so set it first. It then revokes at
    /// Google each account's grant, except a grant meeting-capture shares under the old client
    /// (from `lifefs import mc` or `sources sign-in --import-account`), which stays so
    /// meeting-capture keeps its access. The first id drops nothing. A running server keeps its
    /// cached Drive access tokens until they expire, up to an hour; restart it to drop them at
    /// once.
    #[value(name = "google.client_id")]
    GoogleClientId,
    /// The OAuth client secret, sealed into the secrets table as `google_client_secret`.
    #[value(name = "google.client_secret")]
    GoogleClientSecret,
    /// Deepgram's key, sealed as `transcription_api_key`. The desktop Settings sets it too.
    #[value(name = ApiKey::Transcription.as_str())]
    TranscriptionApiKey,
}

impl RunCommand for SecretsSet {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let value = read_stdin_value()?;
        let settings = settings_service(context, &self.secrets_key).await?;
        let mut out = std::io::stdout().lock();
        match self.name {
            CredentialName::GoogleClientId => {
                let accounts = GoogleAccounts::new(context.store().await?, Arc::new(settings))?;
                let written = accounts
                    .set_oauth_client_id(value.expose().to_owned())
                    .await?;
                writeln!(out, "stored google.client_id in settings")?;
                match written {
                    ClientWrite::SameClient | ClientWrite::FirstClient => {}
                    ClientWrite::NewClient(revoked) => write_revoke(&mut out, revoked)?,
                }
            }
            CredentialName::GoogleClientSecret => {
                let outcome = settings
                    .put_secret(&SecretSlot::GoogleClientSecret, &value)
                    .await?;
                writeln!(out, "stored google.client_secret ({outcome:?})")?;
            }
            CredentialName::TranscriptionApiKey => {
                let outcome = settings
                    .set_api_key(ApiKey::Transcription, value.expose())
                    .await?;
                writeln!(out, "stored transcription_api_key ({outcome:?})")?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn write_revoke(out: &mut impl std::io::Write, revoked: ClientChangeRevoke) -> std::io::Result<()> {
    let ClientChangeRevoke {
        revoke,
        unrevoked_accounts,
        dropped_token_count,
        left_at_google_count,
    } = revoked;
    writeln!(
        out,
        "dropped {dropped_token_count} Google refresh tokens of the old client; \
         revoke at Google: {}",
        revoke_words(revoke)
    )?;
    if !unrevoked_accounts.is_empty() {
        writeln!(
            out,
            "not revoked at Google: {}",
            unrevoked_accounts.join(", ")
        )?;
    }
    if left_at_google_count > 0 {
        writeln!(
            out,
            "left {left_at_google_count} accounts' grants at Google, because meeting-capture \
             shares them, so meeting-capture keeps its access"
        )?;
    }
    writeln!(
        out,
        "a running lifefs server keeps its cached Drive access tokens for up to an hour; \
         restart it to drop them now"
    )
}

const fn revoke_words(outcome: RevokeOutcome) -> &'static str {
    match outcome {
        RevokeOutcome::NoToken => "no grant was revoked",
        RevokeOutcome::AlreadyInvalid => "Google no longer knew them",
        RevokeOutcome::Unreadable => {
            "a token did not open with this key file; revoke at myaccount.google.com/connections"
        }
        RevokeOutcome::GoogleFailed => {
            "Google failed or could not be reached; revoke at myaccount.google.com/connections"
        }
        RevokeOutcome::Revoked => "revoked",
    }
}

pub(crate) fn read_stdin_value() -> anyhow::Result<SecretValue> {
    let stdin = std::io::stdin();
    // A terminal would echo the value as it is typed.
    if stdin.is_terminal() {
        anyhow::bail!("pipe the value into stdin, for example `pbpaste | lifefs secrets set ...`");
    }
    let mut bytes = Vec::new();
    // One byte past the cap tells a value at the cap from a longer one.
    stdin
        .lock()
        .take(MAX_VALUE_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("could not read stdin")?;
    if bytes.len() as u64 > MAX_VALUE_BYTES {
        anyhow::bail!("the value on stdin is over {MAX_VALUE_BYTES} bytes; nothing was stored");
    }
    let text = String::from_utf8(bytes).context("stdin is not UTF-8 text")?;
    let value = text.trim();
    if value.is_empty() {
        anyhow::bail!("stdin is empty; pipe the value in");
    }
    Ok(SecretValue::new(value.to_owned()))
}

/// The settings over the store's database, with secrets sealed under `secrets_key`.
pub(crate) async fn settings_service(
    context: &Context,
    secrets_key: &Path,
) -> anyhow::Result<SettingsService<Store>> {
    let key = SecretKey::load(secrets_key)?;
    Ok(SettingsService::new(context.store().await?, key))
}
