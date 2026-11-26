//! `lifefs sources sign-in google-calendar [google-drive] --secrets-key <file>`: sign a Google
//! account in through the browser for one or more uses, with the same PKCE loopback flow and
//! the same store writes as the app's sign-in (`POST /google/sign-ins`). The refresh token is
//! sealed into the secrets table, the account is added or found by its email, each asked use is
//! switched on. A sign-in never turns the Drive copy on: choose its account in Settings, Storage.
//! `google-drive` asks
//! `drive.file` for the archive (decision 77) and `drive.readonly` to play recordings another
//! app uploaded (decision 107).
//!
//! `--account <email>` presets Google's account chooser. `--import-account <email>` skips the
//! browser and stores a refresh token piped into stdin, for an account meeting-capture already
//! signed in on the same OAuth client. The token is refreshed once and its account email read
//! first; a token of another account is refused and nothing is stored. The store records that
//! meeting-capture shares the account's grant under this client, so a later client change
//! leaves the grant at Google, and Remove warns that it ends meeting-capture's access.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context as _;
use lifefs_core::GoogleUse;
use lifefs_google_accounts::uses::use_of;
use lifefs_google_accounts::{AccountsError, GoogleAccounts};
use lifefs_google_oauth::scopes::{CALENDAR_EVENTS_READONLY, DRIVE_FILE, DRIVE_READONLY};
use lifefs_google_oauth::{GoogleGrant, OAuthClient, SignInRequest, SignedIn, account_of, sign_in};
use lifefs_store::google_accounts::{AccountArrival, TokenSource};

use crate::commands::secrets_set::{read_stdin_value, settings_service};
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct SourcesSignIn {
    /// What to sign in for. Name both to grant both in one consent.
    #[arg(required = true, num_args = 1..)]
    uses: Vec<SignInGrant>,
    /// The key file that seals secrets: the server config's `secrets_key_path`.
    #[arg(long)]
    secrets_key: PathBuf,
    /// Open Google's account chooser on this account.
    #[arg(long, value_name = "EMAIL", conflicts_with = "import_account")]
    account: Option<String>,
    /// Store meeting-capture's refresh token for this account, read from stdin, instead of
    /// opening the browser. A later client change leaves its grant at Google.
    #[arg(long, value_name = "EMAIL")]
    import_account: Option<String>,
}

/// The sources that sign in with an account.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum SignInSource {
    GoogleCalendar,
}

/// What `sources sign-in` signs an account in for: the calendar source, or Drive, which is no
/// source and is not pulled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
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
        let accounts = google_accounts(context, &self.secrets_key).await?;
        let mut uses = self.uses;
        uses.sort_unstable();
        uses.dedup();
        let grants: Vec<GoogleGrant> = uses.into_iter().map(SignInGrant::grant).collect();
        let turn_on: Vec<GoogleUse> = grants.iter().copied().map(use_of).collect();
        let client = google_client(&accounts).await?;
        let (signed_in, source) = if let Some(account) = self.import_account {
            (
                imported(&client, &account).await?,
                TokenSource::MeetingCapture,
            )
        } else {
            let request = SignInRequest {
                grants: grants.clone(),
                login_hint: self.account,
            };
            let signed_in = sign_in(&client, &request, |url| {
                // The URL holds the client id, the PKCE challenge and the state, none of
                // them secret.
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
            (signed_in, TokenSource::LifefsSignIn)
        };
        let recorded = accounts
            .record_sign_in(signed_in, &turn_on, client.client_id(), source)
            .await
            .context("the sign-in finished, but the account was not stored")?;
        let arrival = match recorded.arrival {
            AccountArrival::Added => "added",
            AccountArrival::SignedInAgain => "signed in again",
        };
        let holds = |scope: &str| recorded.granted_scopes.iter().any(|held| held == scope);
        let mut out = std::io::stdout().lock();
        writeln!(out, "{}: {arrival}.", recorded.email)?;
        for (scope, missing) in [
            (CALENDAR_EVENTS_READONLY, "Calendar cannot pull"),
            (DRIVE_FILE, "the archive cannot upload"),
            (
                DRIVE_READONLY,
                "recordings meeting-capture uploaded do not play",
            ),
        ] {
            if !holds(scope) && grants.iter().any(|grant| grant.scopes().contains(&scope)) {
                writeln!(out, "Google did not grant {scope}: {missing}.")?;
            }
        }
        writeln!(
            out,
            "Run `lifefs sources pull google-calendar` to fetch events now."
        )?;
        Ok(ExitCode::SUCCESS)
    }
}

/// A refresh token from stdin, once Google shows it belongs to `account`.
async fn imported(client: &OAuthClient, account: &str) -> anyhow::Result<SignedIn> {
    let refresh_token = read_stdin_value()?;
    let owner = account_of(client, refresh_token.expose()).await.context(
        "could not check which account the refresh token belongs to; nothing was stored",
    )?;
    // Google treats the address case-insensitively and returns it lower-case.
    if !owner.account.eq_ignore_ascii_case(account) {
        anyhow::bail!(
            "the refresh token belongs to {}, not {account}; nothing was stored",
            owner.account
        );
    }
    Ok(SignedIn {
        account: owner.account,
        refresh_token: refresh_token.expose().to_owned(),
        granted_scopes: owner.granted_scopes,
    })
}

/// The Google accounts over the store and the key file's secrets.
pub(crate) async fn google_accounts(
    context: &Context,
    secrets_key: &std::path::Path,
) -> anyhow::Result<GoogleAccounts> {
    let settings = settings_service(context, secrets_key).await?;
    Ok(GoogleAccounts::new(
        context.store().await?,
        Arc::new(settings),
    )?)
}

/// The OAuth client from settings `google.client_id` and the `google_client_secret` secret.
pub(crate) async fn google_client(accounts: &GoogleAccounts) -> anyhow::Result<OAuthClient> {
    match accounts.oauth_client().await {
        Ok(client) => Ok(client),
        Err(AccountsError::ClientNotSet) => anyhow::bail!(
            "google.client_id or google.client_secret is not set; pipe each into \
             `lifefs secrets set <name> --stdin --secrets-key <file>`, the id first"
        ),
        Err(error) => Err(error.into()),
    }
}
