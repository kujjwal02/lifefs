//! `lifefs meetings [--limit N]`: recent calls, newest first, with their state and note progress
//! in the server zone. Its subcommands read the meeting library (`meetings_library.rs`).

use std::io::Write;
use std::process::ExitCode;

use lifefs_core::{Call, ClosedSet};
use lifefs_settings::ServerZone;
use lifefs_store::{NoteProgress, RecentCall};

use super::meetings_library::MeetingsCommand;
use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone;

const MAX_CALLS: u32 = 100;

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct Meetings {
    /// At most this many calls, 1 to 100, the newest first.
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_CALLS)))]
    limit: u32,
    #[command(subcommand)]
    library: Option<MeetingsCommand>,
}

impl RunCommand for Meetings {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        if let Some(library) = self.library {
            return library.run(context).await;
        }
        let store = context.store().await?;
        let zone = server_zone(&store).await?;
        let calls = store.recent_calls(self.limit).await?;
        write_calls(&calls, &zone, std::io::stdout().lock())?;
        Ok(ExitCode::SUCCESS)
    }
}

fn write_calls(
    calls: &[RecentCall],
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    if calls.is_empty() {
        return writeln!(out, "no calls");
    }
    writeln!(
        out,
        "{:<36}  {:<12}  {:<29}  {:<24}  {:>5}  {:<8}  title",
        "call", "source", "started", "state", "lines", "note"
    )?;
    for recent in calls {
        let record = &recent.record;
        writeln!(
            out,
            "{:<36}  {:<12}  {:<29}  {:<24}  {:>5}  {:<8}  {}",
            record.id,
            record.source_kind.as_str(),
            zone.stamp(record.started_at),
            state_text(&record.call),
            record.observation_count,
            note_text(recent.note),
            record.title.as_deref().unwrap_or("(untitled)"),
        )?;
    }
    writeln!(out, "{} calls", calls.len())
}

fn state_text(call: &Call) -> String {
    match call {
        Call::Ended { reason, .. } => format!("ended ({})", reason.as_str()),
        Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => {
            call.kind().as_str().to_owned()
        }
    }
}

const fn note_text(note: NoteProgress) -> &'static str {
    match note {
        NoteProgress::CallOpen => "-",
        NoteProgress::Note(state) => state.as_str(),
    }
}
