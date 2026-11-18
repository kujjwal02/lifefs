//! The lifefs desktop binary. Chrome starts the same binary as the native messaging host, so the
//! launch kind is decided from argv before Tauri or logging can write to stdout.

use std::process::ExitCode;

use lifefs_desktop::Launch;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let first = arguments.next();
    match Launch::from_arguments(first.as_deref(), arguments.next().as_deref()) {
        Launch::NativeHost => lifefs_desktop::host_mode::run(),
        Launch::WriteBindings { path } => match lifefs_desktop::write_bindings(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!(
                    "could not write the command bindings to {}: {error}",
                    path.display()
                );
                ExitCode::FAILURE
            }
        },
        Launch::App => match lifefs_desktop::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("lifefs stopped: {error:#}");
                ExitCode::FAILURE
            }
        },
    }
}
