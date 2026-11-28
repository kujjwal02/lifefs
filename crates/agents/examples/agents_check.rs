//! Live check of the claude-code runner, as `lifefs agents check` will run it.
//! Run it under `env -i HOME=$HOME PATH=/usr/bin:/bin` to mimic a launchd agent.

use std::io::Write as _;

use lifefs_agents::{ClaudeCode, ClaudeModel, ClaudeProfile, HealthOutcome, check};
use lifefs_settings::ServerZone;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<std::process::ExitCode> {
    let health = check(&ClaudeCode::new(
        ClaudeModel::default(),
        ClaudeProfile::Default,
    ))
    .await;
    // A live check has no server to name a zone, so it prints UTC with its label.
    writeln!(std::io::stdout(), "{}", health.line(&ServerZone::utc()))?;
    Ok(match health.outcome {
        HealthOutcome::Ready => std::process::ExitCode::SUCCESS,
        HealthOutcome::Failing(_) => std::process::ExitCode::FAILURE,
    })
}
