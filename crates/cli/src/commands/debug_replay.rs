//! `lifefs debug replay <bundle>`: runs the call detectors over a saved bundle's lines and
//! prints each call's problems and failing layer, in the server zone, beside what the app
//! logged live. The desktop's live feed runs the same `Host`, so both name the same problems at
//! the same times.

mod firings;
mod report;

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_detectors::{CallSnapshot, Host, TraceKey, verdict};
use lifefs_settings::ServerZone;

use super::debug_bundle::Bundle;
use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone_or_utc;
use firings::{LoggedFiring, firings_of, logged_firing_of};
use report::{CallReport, write_json, write_text};

#[derive(clap::Args)]
pub(crate) struct DebugReplay {
    /// A saved bundle folder, a folder of `.jsonl` log files, or one `.jsonl` file.
    bundle: PathBuf,
    /// Only this call: its trace id or its `call.id`.
    #[arg(long)]
    call: Option<String>,
    /// One JSON object per firing, then one per verdict. Times are UTC.
    #[arg(long)]
    json: bool,
}

/// How a replay is written.
#[derive(Debug, Clone, Copy)]
enum Format {
    Text,
    Json,
}

impl RunCommand for DebugReplay {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let zone = server_zone_or_utc(context).await?;
        let path = self.bundle;
        // A bundle is many files read in one blocking pass, off the async thread.
        let bundle = tokio::task::spawn_blocking(move || Bundle::read(&path))
            .await
            .context("the bundle reader stopped")??;
        let mut stderr = std::io::stderr().lock();
        for note in &bundle.notes {
            writeln!(stderr, "{note}")?;
        }
        let format = if self.json {
            Format::Json
        } else {
            Format::Text
        };
        let written = write_replay(
            &bundle,
            self.call.as_deref(),
            format,
            &zone,
            std::io::stdout().lock(),
        );
        match written {
            // A pager or `head` that stops reading has all it wanted.
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
            other => other?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// Feeds the whole bundle to a fresh host once, then writes each chosen call.
fn write_replay(
    bundle: &Bundle,
    wanted_call: Option<&str>,
    format: Format,
    zone: &ServerZone,
    mut out: impl Write,
) -> std::io::Result<()> {
    let Some(bundle_end) = bundle.lines.last().map(|line| line.at) else {
        return writeln!(out, "the bundle holds no line");
    };
    let mut logged: HashMap<TraceKey, Vec<LoggedFiring>> = HashMap::new();
    for (call, firing) in bundle.lines.iter().filter_map(logged_firing_of) {
        logged.entry(call).or_default().push(firing);
    }
    let mut host = Host::new();
    // No time is invented past the bundle: the clock ends at its last line.
    let output = host.feed(&bundle.lines, bundle_end);
    let calls = host.calls();
    if calls.is_empty() && matches!(format, Format::Text) {
        writeln!(
            out,
            "no call lines: the bundle holds no detector line with a call id"
        )?;
    }
    if matches!(format, Format::Text) && !output.refused_lines.is_empty() {
        writeln!(
            out,
            "{} detector lines were refused and changed nothing; the first: {}",
            output.refused_lines.len(),
            output
                .refused_lines
                .first()
                .map_or_else(String::new, |refused| refused.error.to_string())
        )?;
    }
    for call in calls {
        let Some(snapshot) = host.snapshot(&call) else {
            continue;
        };
        if !is_chosen(&call, &snapshot, wanted_call) {
            continue;
        }
        let call_logged = logged.entry(call.clone()).or_default();
        let call_firings = firings_of(&call, &output.edges, &output.notices, call_logged);
        let call_end = match snapshot.phase {
            lifefs_detectors::CallPhase::Ended { at } => at,
            lifefs_detectors::CallPhase::Open => host.clock().unwrap_or(bundle_end),
        };
        let call_verdict = verdict(&snapshot.history, call_end);
        let report = CallReport {
            call: &call,
            snapshot: &snapshot,
            firings: &call_firings,
            logged: call_logged,
            verdict: call_verdict.as_ref(),
            bundle_end: host.clock().unwrap_or(bundle_end),
        };
        match format {
            Format::Text => write_text(&mut out, &report, zone)?,
            Format::Json => write_json(&mut out, &report)?,
        }
    }
    Ok(())
}

fn is_chosen(call: &TraceKey, snapshot: &CallSnapshot, wanted: Option<&str>) -> bool {
    wanted.is_none_or(|wanted| {
        call.as_str() == wanted
            || snapshot
                .call_id
                .as_ref()
                .is_some_and(|call_id| call_id.as_str() == wanted)
    })
}
