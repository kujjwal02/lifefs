//! `lifefs sources pull google-calendar --secrets-key <file>`: one pull of each account with Calendar on,
//! through the same runner the server scheduler uses. Prints the state and write counts.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, SourceConnectionEvent};
use lifefs_google_accounts::GrantLookup;
use lifefs_source_google_calendar::GoogleCalendar;
use lifefs_source_google_calendar::scopes::CALENDAR_EVENTS_READONLY;
use lifefs_source_sdk::Source as _;
use lifefs_source_sdk::{ConnectionKey, PullReport, WriteCounts, pull_once, record};

use crate::commands::sources_sign_in::{SignInSource, google_accounts, google_client};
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
        let google = google_accounts(context, &self.secrets_key).await?;
        let store = context.store().await?;
        let accounts = google.calendar_accounts().await?;
        let mut out = std::io::stdout().lock();
        if accounts.is_empty() {
            writeln!(
                out,
                "no Google account has Calendar on; run `lifefs sources sign-in google-calendar`"
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        let client = google_client(&google).await?;
        let mut has_failure = false;
        for account in accounts {
            let key = ConnectionKey {
                kind: GoogleCalendar::KIND,
                account: account.clone(),
            };
            let lookup = google
                .refresh_token_for(&account, CALENDAR_EVENTS_READONLY)
                .await?;
            let refresh_token = match lookup {
                GrantLookup::Token(refresh_token) => refresh_token,
                GrantLookup::Missing(problem) => {
                    let event = SourceConnectionEvent::AuthLost {
                        problem,
                        at: Timestamp::now(),
                    };
                    let state = record(&store, &key, &event).await?;
                    let state_name = state.kind().as_str();
                    writeln!(
                        out,
                        "{account}  {state_name}: no stored grant holds the calendar scope"
                    )?;
                    has_failure = true;
                    continue;
                }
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
