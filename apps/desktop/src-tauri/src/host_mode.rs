//! Host mode: Chrome starts this binary with the extension's origin as its first argument, and the
//! process relays native messages instead of starting the app.

use std::process::ExitCode;

use crate::app_dirs::AppDirs;

/// Runs the native messaging host on stdio, in the app's data folder, so the host and the drainer
/// share one outbox file. Nothing in this process may write to stdout first.
#[must_use]
pub fn run() -> ExitCode {
    match AppDirs::locate() {
        Ok(dirs) => lifefs_native_host::run_in(dirs.data_dir()),
        Err(error) => {
            eprintln!("lifefs: {error}");
            ExitCode::FAILURE
        }
    }
}
