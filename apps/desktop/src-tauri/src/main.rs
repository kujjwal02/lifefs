//! The lifefs desktop binary. Chrome starts the same binary as the native messaging host, so the
//! launch kind is decided from argv before Tauri or logging can write to stdout.

use std::process::ExitCode;

use lifefs_desktop::Launch;

fn main() -> ExitCode {
    // macOS keeps a process's first privacy answer for its life, so the app reads fresh answers
    // from a short run of itself. That run must print and exit before anything else starts.
    if lifefs_permissions::is_record_reader() {
        lifefs_permissions::print_records();
        return ExitCode::SUCCESS;
    }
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
        Launch::WriteNativeManifest { profile } => {
            match lifefs_desktop::write_native_manifest(&profile) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!(
                        "could not write the native host manifest into {}: {error}",
                        profile.display()
                    );
                    ExitCode::FAILURE
                }
            }
        }
        Launch::MissingPath { usage } => {
            eprintln!("usage: {usage}");
            ExitCode::from(2)
        }
        Launch::App => {
            if let Ok(executable) = std::env::current_exe() {
                lifefs_permissions::read_records_with(executable);
            }
            run_app()
        }
    }
}

fn run_app() -> ExitCode {
    match lifefs_desktop::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lifefs stopped: {error:#}");
            ExitCode::FAILURE
        }
    }
}
