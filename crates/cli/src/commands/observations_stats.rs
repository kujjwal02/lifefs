//! `lifefs observations stats --source meet|slack-huddle --since <UTC> [--json]`: observations
//! of a call source in streams that began at or after `--since`. The e2e driver compares
//! `count` with `last_seq`: equal means no line is missing.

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
    /// Print `{"count":N,"last_seq":N}` only.
    #[arg(long)]
    json: bool,
}

fn parse_call_source(text: &str) -> Result<SourceKind, UnknownVariant> {
    let source: SourceKind = text.parse()?;
    match source {
        SourceKind::Meet | SourceKind::SlackHuddle => Ok(source),
        SourceKind::GoogleCalendar | SourceKind::McLegacy => Err(UnknownVariant {
            field: "source",
            found: text.to_owned(),
            expected: vec!["meet", "slack-huddle"],
        }),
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
