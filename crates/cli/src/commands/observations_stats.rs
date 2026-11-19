//! `lifefs observations stats --source meet|slack-huddle --since <UTC> [--json]`: observations
//! of a call source in streams that began at or after `--since`. `last_seq` is the sum over
//! those streams of each stream's highest seq, because seq restarts at 1 in each session (a
//! rejoin is a new session). So `last_seq` equals `count` when no line is missing, and exceeds
//! it by the number of missing lines otherwise.

use std::io::Write;
use std::process::ExitCode;

use jiff::Timestamp;
use lifefs_core::{ClosedSet, SourceKind, UnknownVariant};

use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct ObservationsStats {
    /// `meet` or `slack-huddle`.
    #[arg(long, value_parser = parse_call_source)]
    source: SourceKind,
    /// UTC, such as `2026-11-19T10:00:00Z`. Streams whose first line is earlier are skipped.
    #[arg(long)]
    since: Timestamp,
    /// Print `{"count":N,"last_seq":N}` only. `last_seq` sums each stream's highest seq, so it
    /// equals `count` when no line is missing.
    #[arg(long)]
    json: bool,
}

fn parse_call_source(text: &str) -> Result<SourceKind, UnknownVariant> {
    let source: SourceKind = text.parse()?;
    match source {
        SourceKind::Meet | SourceKind::SlackHuddle => Ok(source),
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            Err(UnknownVariant {
                field: "source",
                found: text.to_owned(),
                expected: vec!["meet", "slack-huddle"],
            })
        }
    }
}

impl RunCommand for ObservationsStats {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let stats = context
            .store()
            .await?
            .observation_stats(self.source, self.since)
            .await?;
        let mut out = std::io::stdout().lock();
        if self.json {
            let line = serde_json::json!({ "count": stats.count, "last_seq": stats.last_seq });
            writeln!(out, "{line}")?;
        } else {
            writeln!(
                out,
                "{}: {} observations, last seq sum {} ({})",
                self.source.as_str(),
                stats.count,
                stats.last_seq,
                if stats.count == stats.last_seq {
                    "no gap"
                } else {
                    "gap"
                },
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }
}
