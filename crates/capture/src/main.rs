//! The capture helper. The app spawns it, so a crash or a hung Core Audio call never takes the
//! tray down. `record` is the process the app supervises: commands on stdin, reports on stdout.
//! `probe` records the stems at their native rates and reports what the devices did;
//! `record-segment` writes one segment of a call folder through the stem writer, for a run by
//! hand; `devices` lists the Core Audio devices; `await-device-change` exits on the first device
//! change; `repair` recovers the segments a dead writer left open in a call folder.

#[cfg(target_os = "macos")]
mod app_requests;
#[cfg(target_os = "macos")]
mod audio;
#[cfg(target_os = "macos")]
mod devices;
#[cfg(all(target_os = "macos", debug_assertions))]
mod inject;
#[cfg(target_os = "macos")]
mod probe;
#[cfg(target_os = "macos")]
mod record;
#[cfg(target_os = "macos")]
mod video;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use telemetry::debug_mode::DebugModeSwitch;

/// What a JSON line on stdout reports.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum LineKind {
    Status,
    Summary,
    DeviceChanged,
    MicUnavailable,
    StreamLost,
    Permission,
    SystemSleep,
    SystemWake,
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Write the log to `<dir>/capture-<UTC date>.jsonl` instead of stderr. The app passes
    /// its log folder.
    #[arg(long)]
    log_dir: Option<PathBuf>,
    /// A panic dumps the flight recorder into a new folder here. The app passes its debug
    /// folder.
    #[arg(long)]
    debug_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the app: JSON line commands on stdin (`start`, `stop`), reports on stdout. Exits
    /// when stdin closes.
    Record {
        #[arg(long, value_enum, default_value_t = MicChoice::AvoidBluetooth)]
        mic: MicChoice,
    },
    /// Record the stems at native rates and print one status line per second.
    Probe {
        #[arg(long, default_value_t = 60)]
        seconds: u64,
        /// Folder for `mic-native.wav` and `remote-native.wav`.
        #[arg(long)]
        out: PathBuf,
        #[arg(long, value_enum, default_value_t = MicChoice::AvoidBluetooth)]
        mic: MicChoice,
    },
    /// Open the system-audio tap alone, so macOS asks for System Audio Recording when the app
    /// was never asked. Prints the privacy record afterwards as `{"state":"granted"}` or another
    /// state. Opens no mic and writes no file.
    RequestSystemAudio {
        /// How long the tap stays open.
        #[arg(long, default_value_t = 1)]
        seconds: u64,
    },
    /// Record the folder's next segment as 16 kHz stems placed by host time, with
    /// `audio.json`. Prints one status line per second and a summary.
    RecordSegment {
        /// The call folder.
        #[arg(long)]
        folder: PathBuf,
        /// The segment number. Default: one past the folder's highest.
        #[arg(long)]
        segment: Option<u32>,
        /// Default: `manual-record`. Never the folder's name, which holds a call key.
        #[arg(long)]
        call_id: Option<String>,
        #[arg(long, value_enum, default_value_t = PlatformChoice::Other)]
        platform: PlatformChoice,
        #[arg(long, default_value_t = 60)]
        seconds: u64,
        #[arg(long, value_enum, default_value_t = MicChoice::AvoidBluetooth)]
        mic: MicChoice,
    },
    /// Serve the app's video: JSON line commands on stdin (`start` with a window hint, `stop`),
    /// reports on stdout. Records one window through `ScreenCaptureKit`. Exits when stdin closes.
    Video,
    /// Print every window `ScreenCaptureKit` lists, on and off screen, as one JSON array, for
    /// picking a `window_id` by hand.
    Windows {
        /// Only windows of this app.
        #[arg(long)]
        bundle_id: Option<String>,
    },
    /// Print every Core Audio device this process can see, and the mic the rule would record,
    /// as one JSON object. Opens no device. Private aggregates of other processes are not listed.
    Devices {
        /// JSON is the only output format; the flag states it at the call site.
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t = MicChoice::AvoidBluetooth)]
        mic: MicChoice,
    },
    /// Wait until the default input, the default output or the device list changes, or the
    /// time runs out. Prints `{"changed":true}` or `{"changed":false}`. The app runs it while
    /// it backs off after a device failed to open, so a new device ends the wait early.
    AwaitDeviceChange {
        #[arg(long, default_value_t = 300)]
        seconds: u64,
    },
    /// Rebuild the headers of the audio segments a dead writer left open in a call folder and
    /// mark them recovered. Leaves the folder alone while a helper records there. Prints the
    /// outcome as one JSON object.
    Repair {
        /// The call folder.
        #[arg(long)]
        folder: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum PlatformChoice {
    Meet,
    Teams,
    Zoom,
    Slack,
    Other,
}

#[derive(Clone, Copy, ValueEnum)]
enum MicChoice {
    FollowDefault,
    AvoidBluetooth,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_logging(cli.log_dir, cli.debug_dir)?;
    match cli.command {
        Command::Record { mic } => {
            #[cfg(target_os = "macos")]
            return audio::serve(mic);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = mic;
                anyhow::bail!("record needs system audio, which only macOS has yet")
            }
        }
        Command::Probe { seconds, out, mic } => {
            #[cfg(target_os = "macos")]
            return probe::probe(Duration::from_secs(seconds), &out, mic);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (seconds, out, mic);
                anyhow::bail!("probe records system audio on macOS only")
            }
        }
        Command::RequestSystemAudio { seconds } => request_system_audio(seconds),
        Command::RecordSegment {
            folder,
            segment,
            call_id,
            platform,
            seconds,
            mic,
        } => record_fixed_length(folder, segment, call_id, platform, seconds, mic),
        Command::AwaitDeviceChange { seconds } => {
            #[cfg(target_os = "macos")]
            return await_device_change(Duration::from_secs(seconds));
            #[cfg(not(target_os = "macos"))]
            {
                let _ = seconds;
                anyhow::bail!("await-device-change watches Core Audio on macOS only")
            }
        }
        Command::Video => {
            #[cfg(target_os = "macos")]
            return video::serve();
            #[cfg(not(target_os = "macos"))]
            {
                anyhow::bail!("video records through ScreenCaptureKit, which only macOS has")
            }
        }
        Command::Windows { bundle_id } => {
            #[cfg(target_os = "macos")]
            return print_windows(bundle_id.as_deref());
            #[cfg(not(target_os = "macos"))]
            {
                let _ = bundle_id;
                anyhow::bail!("windows lists ScreenCaptureKit windows on macOS only")
            }
        }
        Command::Repair { folder } => repair(&folder),
        Command::Devices { json: _, mic } => {
            #[cfg(target_os = "macos")]
            return print_devices(mic.rule());
            #[cfg(not(target_os = "macos"))]
            {
                let _ = mic;
                anyhow::bail!("devices lists Core Audio devices on macOS only")
            }
        }
    }
}

fn record_fixed_length(
    folder: PathBuf,
    segment: Option<u32>,
    call_id: Option<String>,
    platform: PlatformChoice,
    seconds: u64,
    mic: MicChoice,
) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    return record::record(&record::RecordRequest {
        folder,
        segment,
        call_id,
        platform: platform.platform(),
        length: Duration::from_secs(seconds),
        mic,
    });
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (folder, segment, call_id, platform, seconds, mic);
        anyhow::bail!("record-segment needs system audio, which only macOS has yet")
    }
}

fn request_system_audio(seconds: u64) -> anyhow::Result<()> {
    let state = capture::request_system_audio(Duration::from_secs(seconds));
    print_json_line(&serde_json::json!({ "state": state }))
}

fn repair(folder: &Path) -> anyhow::Result<()> {
    let audio = stem_writer::repair_folder(folder)?;
    let video = video_capture::repair_folder(folder)?;
    let outcome = serde_json::json!({ "audio": audio, "video": video });
    print_json_line(&outcome)
}

/// Writes one JSON line to stdout, where the caller of a subcommand reads its answer.
fn print_json_line(line: &impl serde::Serialize) -> anyhow::Result<()> {
    writeln!(std::io::stdout(), "{}", serde_json::to_string(line)?)?;
    Ok(())
}

/// Turns the log file to DEBUG and back at the app's `set_debug`.
static DEBUG_MODE_SWITCH: OnceLock<DebugModeSwitch> = OnceLock::new();

// The app passes both folders. Run by hand, the helper logs to stderr. A log folder that will
// not open also falls back to stderr, which the app sends to a file: a recording must not fail
// over its log.
fn init_logging(
    log_dir: Option<PathBuf>,
    debug_dir: Option<PathBuf>,
) -> Result<(), telemetry::InitError> {
    let config = |log_sink, panic_dump_dir| telemetry::TelemetryConfig {
        service: telemetry::Service::CaptureHelper,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink,
        panic_dump_dir,
    };
    let file_level = match log_dir {
        Some(dir) => match telemetry::init(config(
            telemetry::LogSink::DailyFiles { dir: dir.clone() },
            debug_dir.clone(),
        )) {
            Err(telemetry::InitError::LogFile(error)) => {
                let file_level = telemetry::init(config(telemetry::LogSink::Stderr, debug_dir))?;
                tracing::warn!(
                    file.directory = %dir.display(),
                    exception.message = %error,
                    "could not open the log folder; logging to stderr"
                );
                file_level
            }
            opened => opened?,
        },
        None => telemetry::init(config(telemetry::LogSink::Stderr, debug_dir))?,
    };
    let _first_init = DEBUG_MODE_SWITCH.set(DebugModeSwitch::new(file_level));
    Ok(())
}

#[cfg(target_os = "macos")]
impl PlatformChoice {
    fn platform(self) -> lifefs_core::Platform {
        match self {
            Self::Meet => lifefs_core::Platform::Meet,
            Self::Teams => lifefs_core::Platform::Teams,
            Self::Zoom => lifefs_core::Platform::Zoom,
            Self::Slack => lifefs_core::Platform::Slack,
            Self::Other => lifefs_core::Platform::Other,
        }
    }
}

#[cfg(target_os = "macos")]
impl MicChoice {
    fn rule(self) -> capture::MicRule {
        match self {
            Self::FollowDefault => capture::MicRule::FollowDefault,
            Self::AvoidBluetooth => capture::MicRule::AvoidBluetooth,
        }
    }
}

#[cfg(target_os = "macos")]
fn print_devices(rule: capture::MicRule) -> anyhow::Result<()> {
    #[derive(serde::Serialize)]
    struct DeviceReport {
        devices: Vec<capture::HalDevice>,
        mic_pick: capture::MicPick,
    }
    let report = DeviceReport {
        devices: capture::hal_devices()?,
        mic_pick: capture::mic_pick(&capture::MicRequest::call_start(rule))?,
    };
    print_json_line(&report)
}

#[cfg(target_os = "macos")]
fn print_windows(bundle_id: Option<&str>) -> anyhow::Result<()> {
    video_capture::mac::window::connect_window_server();
    let windows = video_capture::mac::window::list_windows().map_err(anyhow::Error::msg)?;
    let windows: Vec<_> = windows
        .into_iter()
        .filter(|window| bundle_id.is_none_or(|wanted| window.bundle_id.as_deref() == Some(wanted)))
        .collect();
    println!("{}", serde_json::to_string(&windows)?);
    Ok(())
}

/// Reads the listeners' flag, which only a HAL callback sets, so the HAL is not polled.
#[cfg(target_os = "macos")]
fn await_device_change(limit: Duration) -> anyhow::Result<()> {
    const CHECK_INTERVAL: Duration = Duration::from_millis(100);
    capture::watch_hal_changes()?;
    let started = std::time::Instant::now();
    let is_changed = loop {
        let changes = capture::take_hal_changes();
        if changes.any() {
            tracing::info!(
                hal.default_input_changed = changes.default_input,
                hal.default_output_changed = changes.default_output,
                hal.device_list_changed = changes.device_list,
                "device.changed"
            );
            break true;
        }
        if started.elapsed() >= limit {
            break false;
        }
        std::thread::sleep(CHECK_INTERVAL);
    };
    print_json_line(&serde_json::json!({ "changed": is_changed }))
}
