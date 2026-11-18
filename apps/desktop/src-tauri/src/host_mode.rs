//! Host mode: Chrome starts this binary with the extension's origin as its first argument, and the
//! process relays native messages instead of starting the app. `lifefs_native_host` (the host
//! agent's crate) does the work; until it is merged this binary refuses host mode.

use std::process::ExitCode;

/// Runs the native messaging host on stdio. Nothing in this process may write to stdout first.
#[must_use]
pub fn run() -> ExitCode {
    // At merge this becomes `lifefs_native_host::run_in(AppDirs::locate()?.data_dir())`, so the
    // host and the drainer share one outbox file.
    eprintln!("lifefs: this build has no native messaging host yet");
    ExitCode::FAILURE
}
