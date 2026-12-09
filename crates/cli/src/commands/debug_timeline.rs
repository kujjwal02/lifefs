//! `lifefs debug timeline`: log lines of every service on one clock, in the server zone.

mod by_minute;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use jiff::Timestamp;
use telemetry::Service;
use telemetry::timeline::{Timeline, TimelineQuery};
use telemetry::trace::TraceId;

use crate::registry::{Context, RunCommand};
use crate::shown_zone::server_zone_or_utc;
use crate::when::When;

#[derive(clap::Args)]
pub(crate) struct DebugTimeline {
    /// The log folder. Default: `LIFEFS_LOG_DIR`, or the desktop app's log folder.
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// Only these services: desktop, server or cli. Repeat for more. Default: all.
    #[arg(long = "service", value_parser = parse_service)]
    services: Vec<Service>,
    /// Start of the window: a span back from now (`90m`, `2h`), a time in the server zone
    /// (`2026-11-18 16:00`), or an RFC 3339 time with its offset.
    #[arg(long, default_value = "1h", value_parser = When::parse)]
    since: When,
    /// End of the window, in the same forms as `--since`. Default: now.
    #[arg(long, value_parser = When::parse)]
    until: Option<When>,
    /// Only the lines of this trace: 32 lowercase hex digits.
    #[arg(long, value_parser = parse_trace_id, conflicts_with = "call")]
    trace: Option<String>,
    /// Only the lines of this call's trace, by call id.
    #[arg(long)]
    call: Option<String>,
    /// One row per minute instead of one per line: lines logged, speech, stem levels, caption
    /// lines and problems. Levels and speech show only when the log files hold DEBUG lines.
    #[arg(long)]
    by_minute: bool,
}

impl RunCommand for DebugTimeline {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let log_dir = self
            .log_dir
            .unwrap_or_else(|| context.config.log_dir.clone());
        if !log_dir.is_dir() {
            anyhow::bail!("log folder {} does not exist", log_dir.display());
        }
        let zone = server_zone_or_utc(context).await?;
        let now = Timestamp::now();
        let since = self.since.resolve(now, &zone, "--since")?;
        let until = match self.until {
            Some(until) => until.resolve(now, &zone, "--until")?,
            None => now,
        };
        if since > until {
            anyhow::bail!("--since must be before --until");
        }
        let services = if self.services.is_empty() {
            Service::ALL.to_vec()
        } else {
            self.services
        };
        let trace_id = self
            .trace
            .or_else(|| self.call.map(|call| TraceId::for_call(&call).to_string()));
        let query = TimelineQuery {
            services,
            since,
            until,
            trace_id,
        };
        // Days of log files are blocking reads; they run off the async thread.
        let timeline =
            tokio::task::spawn_blocking(move || Timeline::read_log_dir(&log_dir, &query))
                .await
                .context("the log reader stopped")??;
        let shown_at = |at| zone.shown(at, "%Y-%m-%d %H:%M:%S%.3f");
        let stdout = std::io::stdout().lock();
        let written = if self.by_minute {
            by_minute::write_by_minute(&timeline.lines, &zone, stdout)
        } else {
            timeline.write(shown_at, stdout)
        };
        match written {
            // A pager or `head` that stops reading has all it wanted.
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
            other => other?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn parse_service(text: &str) -> Result<Service, telemetry::ServiceError> {
    Service::parse("--service", text)
}

fn parse_trace_id(text: &str) -> Result<String, String> {
    let is_trace_id = text.len() == 32
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f'));
    if is_trace_id {
        Ok(text.to_owned())
    } else {
        Err(format!("--trace is {text:?}; use 32 lowercase hex digits"))
    }
}
