//! `lifefs sources pull google-calendar --secrets-key <file>`: one pull of each signed-in account,
//! through the same runner the server scheduler uses. Prints the state and write counts.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use jiff::Timestamp;
use lifefs_core::{AuthProblem, ClosedSet as _, SourceConnectionEvent};
use lifefs_settings::SecretSlot;
use lifefs_source_google_calendar::GoogleCalendar;
use lifefs_source_sdk::Source as _;
use lifefs_source_sdk::{ConnectionKey, PullReport, WriteCounts, pull_once, record};

use crate::commands::secrets_set::settings_service;
use crate::commands::sources_sign_in::{SignInSource, google_client};
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct SourcesPull {
    source: SignInSource,
    /// The key file that seals secrets: the server config's `secrets_key_path`.
    #[arg(long)]
    secrets_key: PathBuf,
}

impl RunCommand for SourcesPull {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        match self.source {
            SignInSource::GoogleCalendar => {}
        }
        let settings = settings_service(context, &self.secrets_key).await?;
        let store = context.store().await?;
        let accounts = settings.settings().await?.google.accounts;
        let mut out = std::io::stdout().lock();
        if accounts.is_empty() {
            writeln!(
                out,
                "no Google account is signed in; run `lifefs sources sign-in google-calendar`"
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        let client = google_client(&settings).await?;
        let mut has_failure = false;
        for account in accounts {
            let key = ConnectionKey {
                kind: GoogleCalendar::KIND,
                account: account.clone(),
            };
            let slot = SecretSlot::GoogleRefreshToken {
                account: account.clone(),
            };
            let Some(refresh_token) = settings.secret(&slot).await? else {
                let event = SourceConnectionEvent::AuthLost {
                    problem: AuthProblem::NotSignedIn,
                    at: Timestamp::now(),
                };
                let state = record(&store, &key, &event).await?;
                let state_name = state.kind().as_str();
                writeln!(out, "{account}  {state_name}: no refresh token stored")?;
                has_failure = true;
                continue;
            };
            let source = GoogleCalendar::new(
                client.clone(),
                account.clone(),
                refresh_token.expose().to_owned(),
            );
            let report = pull_once(&source, &account, &store, Timestamp::now()).await?;
            has_failure |= matches!(report, PullReport::Failed { .. });
            writeln!(out, "{account}  {}", report_text(&report))?;
        }
        Ok(if has_failure {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        })
    }
}

fn report_text(report: &PullReport) -> String {
    let counts_text = |counts: &WriteCounts| {
        format!(
            "{} new, {} unchanged, {} conflicts",
            counts.inserted, counts.unchanged, counts.conflicts
        )
    };
    match report {
        PullReport::Skipped { state } => format!("{}: skipped", state.kind().as_str()),
        PullReport::Pulled { state, counts, .. } => {
            format!("{}: {}", state.kind().as_str(), counts_text(counts))
        }
        PullReport::CursorDropped { state, counts } => format!(
            "{}: cursor dropped, next pull starts over; {}",
            state.kind().as_str(),
            counts_text(counts)
        ),
        PullReport::Failed {
            state,
            counts,
            error,
        } => {
            tracing::warn!(
                error.kind = error.kind(),
                lifecycle.name = "source_connection",
                lifecycle.to = state.kind().as_str(),
                "source pull failed"
            );
            format!(
                "{}: {error}; {}",
                state.kind().as_str(),
                counts_text(counts)
            )
        }
    }
}
