//! `lifefs sources sign-in google-calendar --secrets-key <file>`: sign a Google account in through
//! the browser. The refresh token goes into the secrets table, the account into settings
//! `google.accounts`, and the connection becomes healthy.
//!
//! `lifefs sources sign-in google-drive --secrets-key <file>`: the same for Drive, with the
//! `drive.file` scope for the archive (decision 77) and `drive.readonly` to play recordings
//! another app uploaded. The account goes into `drive.account`, and the scopes Google granted go
//! into the store, where the server reads whether the grant can stream. The server records the
//! Drive connection at the next token request.
//!
//! `--import-account <email>` skips the browser and stores a refresh token piped into stdin, for
//! an account another app on the same OAuth client already signed in. The token is refreshed once
//! and its account email read first; a token of another account is refused and nothing is stored.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceConnectionEvent, SourceKind};
use lifefs_settings::{SecretSlot, SecretValue, Settings, SettingsCommand, SettingsService};
use lifefs_source_google_calendar::scopes::DRIVE_READONLY;
use lifefs_source_google_calendar::{GoogleGrant, OAuthClient, account_of, sign_in};
use lifefs_source_sdk::{ConnectionKey, record};
use lifefs_store::Store;

use crate::commands::secrets_set::{read_stdin_value, settings_service};
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct SourcesSignIn {
    source: SignInGrant,
    /// The key file that seals secrets: the server config's `secrets_key_path`.
    #[arg(long)]
    secrets_key: PathBuf,
    /// Store a refresh token read from stdin for this account, instead of opening the browser.
    #[arg(long, value_name = "EMAIL")]
    import_account: Option<String>,
}

/// The sources that sign in with an account.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum SignInSource {
    GoogleCalendar,
}

/// What `sources sign-in` signs an account in for: a source, or the Drive archive, which is no
/// source and is not pulled.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum SignInGrant {
    GoogleCalendar,
    /// The Drive archive of call media, and playback of recordings stored on Drive.
    GoogleDrive,
}

impl SignInGrant {
    const fn grant(self) -> GoogleGrant {
        match self {
            Self::GoogleCalendar => GoogleGrant::Calendar,
            Self::GoogleDrive => GoogleGrant::Drive,
        }
    }
}

impl RunCommand for SourcesSignIn {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let settings = settings_service(context, &self.secrets_key).await?;
        let (account, refresh_token, granted_scopes) = if let Some(account) = self.import_account {
            let refresh_token = read_stdin_value()?;
            let client = google_client(&settings).await?;
            let owner = account_of(&client, refresh_token.expose()).await.context(
                "could not check which account the refresh token belongs to; nothing was stored",
            )?;
            // Google treats the address case-insensitively and returns it lower-case.
            if !owner.account.eq_ignore_ascii_case(&account) {
                anyhow::bail!(
                    "the refresh token belongs to {}, not {account}; nothing was stored",
                    owner.account
                );
            }
            (owner.account, refresh_token, owner.granted_scopes)
        } else {
            let client = google_client(&settings).await?;
            let signed_in = sign_in(&client, self.source.grant(), |url| {
                // The URL holds the client id, the PKCE challenge and the state, none of them
                // secret.
                let mut out = std::io::stdout().lock();
                writeln!(
                    out,
                    "Opening Google sign-in. If no browser opens, visit:\n{url}"
                )
                .map_err(|error| error.to_string())?;
                // A machine with no browser still has the printed URL.
                open::that_detached(url.as_str()).ok();
                Ok(())
            })
            .await?;
            (
                signed_in.account,
                SecretValue::new(signed_in.refresh_token),
                signed_in.granted_scopes,
            )
        };
        let grant = SignedInGrant {
            account,
            refresh_token,
            granted_scopes,
        };
        match self.source {
            SignInGrant::GoogleCalendar => store_calendar_account(context, &settings, grant).await,
            SignInGrant::GoogleDrive => store_drive_account(context, &settings, grant).await,
        }
    }
}

/// One account's finished sign-in, from the browser or an imported refresh token.
struct SignedInGrant {
    account: String,
    refresh_token: SecretValue,
    /// Every scope Google's token reply listed for the grant.
    granted_scopes: Vec<String>,
}

/// Stores the calendar grant, lists the account and records the connection as authorized.
async fn store_calendar_account(
    context: &Context,
    settings: &SettingsService<Store>,
    grant: SignedInGrant,
) -> anyhow::Result<ExitCode> {
    let SignedInGrant {
        account,
        refresh_token,
        ..
    } = grant;
    let slot = SecretSlot::GoogleRefreshToken {
        account: account.clone(),
    };
    settings.put_secret(&slot, &refresh_token).await?;
    add_account(settings, &account).await?;
    let key = ConnectionKey {
        kind: SourceKind::GoogleCalendar,
        account: account.clone(),
    };
    let event = SourceConnectionEvent::Authorized {
        at: Timestamp::now(),
    };
    let state = record(&context.store().await?, &key, &event)
        .await
        .context("the refresh token is stored, but the connection state was not recorded")?;
    writeln!(
        std::io::stdout().lock(),
        "signed in {account}; connection {}. Run `lifefs sources pull google-calendar` to \
         fetch events now.",
        state.kind().as_str()
    )?;
    Ok(ExitCode::SUCCESS)
}

/// Stores the Drive grant and its scopes, and names its account in `drive.account`. The server
/// records the Drive connection at the archive's next token request.
async fn store_drive_account(
    context: &Context,
    settings: &SettingsService<Store>,
    grant: SignedInGrant,
) -> anyhow::Result<ExitCode> {
    let SignedInGrant {
        account,
        refresh_token,
        granted_scopes,
    } = grant;
    let slot = SecretSlot::DriveRefreshToken {
        account: account.clone(),
    };
    settings.put_secret(&slot, &refresh_token).await?;
    set_drive_account(settings, &account).await?;
    context
        .store()
        .await?
        .record_drive_grant_scopes(&account, &granted_scopes)
        .await
        .context("the refresh token is stored, but its scopes were not recorded")?;
    let can_stream = granted_scopes.iter().any(|scope| scope == DRIVE_READONLY);
    let playback = if can_stream {
        "Recordings stored only on Drive play in the app."
    } else {
        "Without drive.readonly, recordings meeting-capture uploaded do not play in the app."
    };
    writeln!(
        std::io::stdout().lock(),
        "signed in {account} for the Drive archive. Turn the archive on with \
         media.archive_enabled. {playback}"
    )?;
    Ok(ExitCode::SUCCESS)
}

/// The OAuth client from settings `google.client_id` and the `google_client_secret` secret.
pub(crate) async fn google_client(
    settings: &SettingsService<Store>,
) -> anyhow::Result<OAuthClient> {
    let missing = |name: &str| {
        anyhow::anyhow!(
            "{name} is not set; pipe it into `lifefs secrets set {name} --stdin --secrets-key <file>`"
        )
    };
    let client_id = settings
        .settings()
        .await?
        .google
        .client_id
        .ok_or_else(|| missing("google.client_id"))?;
    let client_secret = settings
        .secret(&SecretSlot::GoogleClientSecret)
        .await?
        .ok_or_else(|| missing("google.client_secret"))?;
    Ok(OAuthClient::new(
        client_id,
        client_secret.expose().to_owned(),
    )?)
}

/// Appends the account to `google.accounts`, which is also the match tie-break order. An account
/// already listed keeps its place.
async fn add_account(settings: &SettingsService<Store>, account: &str) -> anyhow::Result<()> {
    let current: Settings = settings.settings().await?;
    if current.google.accounts.iter().any(|known| known == account) {
        return Ok(());
    }
    let mut next = current;
    next.google.accounts.push(account.to_owned());
    settings
        .execute(SettingsCommand::Save(Box::new(next)))
        .await?;
    Ok(())
}

/// Sets `drive.account`, the account whose Drive grant the archive uses.
async fn set_drive_account(settings: &SettingsService<Store>, account: &str) -> anyhow::Result<()> {
    let mut next: Settings = settings.settings().await?;
    if next.drive.account.as_deref() == Some(account) {
        return Ok(());
    }
    next.drive.account = Some(account.to_owned());
    settings
        .execute(SettingsCommand::Save(Box::new(next)))
        .await?;
    Ok(())
}
