//! Host mode: Chrome starts this binary with the extension's origin as its first argument, and the
//! process relays native messages instead of starting the app.

use std::process::ExitCode;

use crate::app_dirs::AppDirs;

/// Runs the native messaging host on stdio, in the app's data folder, so the host and the drainer
/// share one outbox file. Nothing in this process may write to stdout first, so logs go to the
/// app's log folder as `native-host-<date>.jsonl`.
#[must_use]
pub fn run() -> ExitCode {
    let dirs = match AppDirs::locate() {
        Ok(dirs) => dirs,
        Err(error) => {
            eprintln!("lifefs: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Chrome shows stderr nowhere, so a host without logs still serves rather than exit.
    if let Err(error) = telemetry::init(telemetry::TelemetryConfig {
        service: telemetry::Service::NativeHost,
        service_version: env!("CARGO_PKG_VERSION"),
        log_sink: telemetry::LogSink::DailyFiles { dir: dirs.logs() },
        panic_dump_dir: Some(dirs.crash_dumps()),
    }) {
        eprintln!("lifefs: host logging did not start: {error}");
    }
    lifefs_native_host::run_in(dirs.data_dir(), &dirs.crash_dumps())
}
