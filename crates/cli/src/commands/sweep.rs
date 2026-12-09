//! `lifefs sweep`: runs the server's pipeline sweep now, as it runs every 5 minutes: queue the
//! next step of every chain a crash broke, queue due extraction reruns, run due purges, try
//! failed titles again and pull Google Calendar. The server does the work, so the command
//! needs only a token that may run it.

use std::io::Write as _;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use reqwest::Method;
use serde::Deserialize;

use crate::registry::{Context, RunCommand};
use crate::server_client::{ServerClient, refusal_text};

/// A sweep pulls calendars and calls the title model, so it takes longer than a read.
const SWEEP_TIMEOUT: Duration = Duration::from_mins(5);

#[derive(clap::Args)]
pub(crate) struct Sweep {}

/// What one sweep did, as `POST /pipeline/sweep` reports it.
// Unknown fields fail loudly so a server newer than this build is not read as a partial report.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SweepReport {
    repaired_chains: u64,
    extraction_reruns_queued: u64,
    titles_retried: u64,
    calendar_accounts_pulled: u64,
}

impl RunCommand for Sweep {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let client = ServerClient::connect(&context.config, SWEEP_TIMEOUT)?;
        let response = client
            .request(Method::POST, &["pipeline", "sweep"])?
            .send()
            .await
            .context("lifefs-server cannot be reached; check LIFEFS_SERVER_URL")?;
        if !response.status().is_success() {
            anyhow::bail!("{}", refusal_text(response).await);
        }
        let report: SweepReport = response
            .json()
            .await
            .context("lifefs-server sent a sweep report this build cannot read")?;
        writeln!(
            std::io::stdout().lock(),
            "repaired {} chains, queued {} extraction reruns, retried {} titles, pulled {} calendar accounts",
            report.repaired_chains,
            report.extraction_reruns_queued,
            report.titles_retried,
            report.calendar_accounts_pulled,
        )?;
        Ok(ExitCode::SUCCESS)
    }
}
