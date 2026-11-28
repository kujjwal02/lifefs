//! Live check of the logging runtime. Usage: `telemetry_live <mode> <log dir>`, where mode is
//! `log`, `unknown-key`, `panic` or `timeline`. See the telemetry handoff for the steps.

use std::io::Write as _;
use std::path::PathBuf;

use jiff::{SignedDuration, Timestamp};
use lifefs_telemetry::timeline::{Timeline, TimelineQuery};
use lifefs_telemetry::{LogSink, Service, TelemetryConfig, drop_counts, init, spans};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let mode = arguments.next().unwrap_or_default();
    let log_dir = PathBuf::from(arguments.next().ok_or("missing the log folder argument")?);
    match mode.as_str() {
        "log" => log_lines(log_dir),
        "unknown-key" => log_unknown_key(log_dir),
        "panic" => panic_once(log_dir),
        "timeline" => print_timeline(&log_dir),
        other => {
            Err(format!("mode {other:?}; valid options: log, unknown-key, panic, timeline").into())
        }
    }
}

fn start(log_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    init(TelemetryConfig {
        service: Service::Server,
        service_version: env!("CARGO_PKG_VERSION"),
        panic_dump_dir: Some(log_dir.join("debug")),
        log_sink: LogSink::DailyFiles { dir: log_dir },
    })?;
    Ok(())
}

fn log_lines(log_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    start(log_dir)?;
    spans::call_span("call-live-1").in_scope(|| {
        spans::job_attempt_span("job-7", "extract", 1).in_scope(|| {
            // A quoted key skips the static lint, so the run shows the layer dropping it.
            tracing::info!(
                duration_ms = 42,
                "api_token" = "live-secret-value",
                "job finished"
            );
            tracing::warn!(
                exception.message = "text only in the text file",
                "job warned"
            );
        });
    });
    report_drops()
}

fn log_unknown_key(log_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    start(log_dir)?;
    // A debug build stops here; a release build drops the key and counts it.
    tracing::info!("job.unregistered" = 1, "line with an unknown key");
    report_drops()
}

#[expect(clippy::panic, reason = "the live check needs a real panic")]
fn panic_once(log_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    start(log_dir)?;
    tracing::debug!("a recorder line before the panic");
    panic!("live check panic");
}

fn print_timeline(log_dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let now = Timestamp::now();
    let query = TimelineQuery {
        services: Service::ALL.to_vec(),
        since: now.checked_sub(SignedDuration::from_hours(1))?,
        until: now,
        trace_id: None,
    };
    // A live check has no server to name a zone, so it prints UTC with its label.
    Timeline::read_log_dir(log_dir, &query)?.write(
        |at| at.strftime("%Y-%m-%d %H:%M:%S%.3f UTC").to_string(),
        std::io::stdout().lock(),
    )?;
    Ok(())
}

fn report_drops() -> Result<(), Box<dyn std::error::Error>> {
    let counts = serde_json::to_string(&drop_counts())?;
    writeln!(std::io::stdout().lock(), "drop counts: {counts}")?;
    Ok(())
}
