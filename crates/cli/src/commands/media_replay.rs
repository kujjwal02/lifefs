//! `lifefs media replay`: applies every stored media line its call's media record has not taken,
//! and rebuilds a lost record up to `Archived`. The server's hourly replay job runs the same
//! store call; this runs it now.

use std::io::Write as _;
use std::process::ExitCode;

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct ReplayMediaLines {}

impl RunCommand for ReplayMediaLines {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let replay = context.store().await?.replay_media_lines().await?;
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "{} media lines applied; {} still wait for their call or record",
            replay.applied, replay.waiting
        )?;
        if replay.unreadable.is_empty() {
            return Ok(ExitCode::SUCCESS);
        }
        for observation in &replay.unreadable {
            writeln!(
                out,
                "observation {observation} is no call-audio line; skipped"
            )?;
        }
        Ok(ExitCode::FAILURE)
    }
}
