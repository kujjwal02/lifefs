//! The command line, the check's telemetry, and one result row per case.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

use anyhow::Context as _;
use capture_protocol::WindowHint;
use clap::Parser;
use lifefs_detectors::Host;

use crate::cases::{self, Case, HelperKind};
use crate::checks::{CheckTools, check_case};
use crate::driver::{CasePaths, Setup, run_case};

const FINDER_BUNDLE_ID: &str = "com.apple.finder";
/// Finder needs a moment to list the window it opened.
const WINDOW_OPEN_WAIT: Duration = Duration::from_secs(2);
/// About 1 MB of lines. A case logs under 10 detector lines a second.
const TAP_CAPACITY: usize = 2048;

#[derive(Parser)]
#[command(
    about = "Run LIFEFS_CAPTURE_INJECT faults through a debug lifefs-capture and check the detectors"
)]
struct Cli {
    /// A debug build of `lifefs-capture`.
    #[arg(long)]
    helper: PathBuf,
    /// The `lifefs` binary, for the replay check.
    #[arg(long)]
    lifefs: PathBuf,
    /// The run's folder: logs, call folders, debug folders and replay bundles.
    #[arg(long)]
    out: PathBuf,
    /// The cases to run. None runs them all.
    cases: Vec<String>,
}

/// What one case came to.
enum CaseVerdict {
    Passed,
    Failed(String),
}

pub(crate) fn main() -> ExitCode {
    match check_all(&Cli::parse()) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_failed_count) => ExitCode::FAILURE,
        Err(error) => {
            print_row(&format!("capture-check: {error:#}"));
            ExitCode::FAILURE
        }
    }
}

/// Runs the chosen cases and prints a row for each. Returns how many failed.
fn check_all(cli: &Cli) -> anyhow::Result<usize> {
    let chosen = cases::chosen(&cli.cases)?;
    let log_dir = cli.out.join("logs");
    std::fs::create_dir_all(&log_dir)
        .with_context(|| format!("could not create {}", log_dir.display()))?;
    let file_level = telemetry::init(telemetry::TelemetryConfig {
        service: telemetry::Service::CaptureCheck,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink: telemetry::LogSink::DailyFiles {
            dir: log_dir.clone(),
        },
        panic_dump_dir: Some(cli.out.join("debug")),
    })?;
    // The level lines are DEBUG; the replay reads them from the file.
    file_level
        .set(telemetry::FileLevel::Debug)
        .context("could not turn the check's log file to DEBUG")?;
    let lines = telemetry::install_line_tap(lifefs_detectors::is_detector_line, TAP_CAPACITY)?;
    let has_video_case = chosen.iter().any(|case| case.helper == HelperKind::Video);
    let mut setup = Setup {
        helper_path: cli.helper.clone(),
        out: cli.out.clone(),
        lines,
        host: Host::new(),
        window_hint: if has_video_case {
            Some(finder_window()?)
        } else {
            None
        },
    };
    let tools = CheckTools {
        lifefs_path: &cli.lifefs,
        log_dir: &log_dir,
    };
    print_row(&format!(
        "capture-check: {} case(s), output in {}",
        chosen.len(),
        cli.out.display()
    ));
    let mut failed_count = 0;
    for case in &chosen {
        let verdict = run_and_check(&mut setup, &tools, case)
            .unwrap_or_else(|error| CaseVerdict::Failed(format!("{error:#}")));
        let row = match verdict {
            CaseVerdict::Passed => "pass".to_owned(),
            CaseVerdict::Failed(failure) => {
                failed_count += 1;
                format!("fail: {failure}")
            }
        };
        print_row(&format!("{:<26} {row}", case.name));
    }
    print_row(&format!(
        "{} passed, {failed_count} failed",
        chosen.len() - failed_count
    ));
    Ok(failed_count)
}

fn run_and_check(
    setup: &mut Setup,
    tools: &CheckTools<'_>,
    case: &Case,
) -> anyhow::Result<CaseVerdict> {
    let run = run_case(setup, case)?;
    let failure = check_case(tools, case, &CasePaths::of(&setup.out, case), &run)?;
    Ok(failure.map_or(CaseVerdict::Passed, CaseVerdict::Failed))
}

/// The run's rows go to stdout, where `just inject-check` shows them.
fn print_row(row: &str) {
    // A closed stdout leaves the exit code to tell the outcome.
    let _unheard = writeln!(std::io::stdout(), "{row}");
}

/// Opens a Finder window on the home folder and returns its hint, as the huddle watcher hands
/// one to the video helper.
fn finder_window() -> anyhow::Result<WindowHint> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Command::new("open")
        .arg(home)
        .status()
        .context("could not run open")?;
    std::thread::sleep(WINDOW_OPEN_WAIT);
    video_capture::mac::window::connect_window_server();
    let windows = video_capture::mac::window::list_windows()
        .map_err(|message| anyhow::anyhow!("could not list windows: {message}"))?;
    let window = windows
        .into_iter()
        .find(|window| {
            window.bundle_id.as_deref() == Some(FINDER_BUNDLE_ID)
                && window.is_on_screen
                && window.layer == 0
        })
        .context("no on-screen Finder window; is Screen Recording allowed for this terminal?")?;
    Ok(WindowHint {
        bundle_id: FINDER_BUNDLE_ID.to_owned(),
        title: window.title,
        pid: Some(window.pid),
        window_id: window.window_id,
    })
}
