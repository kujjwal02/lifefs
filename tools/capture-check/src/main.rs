//! `capture-check`: runs each `LIFEFS_CAPTURE_INJECT` fault through a debug `lifefs-capture`
//! helper, feeds the helper's reports to the detectors as the desktop does, and checks that the
//! expected problem is raised, the recorders dumped, and `lifefs debug replay` agrees. macOS
//! only: the helpers record through Core Audio and `ScreenCaptureKit`.

#[cfg(target_os = "macos")]
mod cases;
#[cfg(target_os = "macos")]
mod checks;
#[cfg(target_os = "macos")]
mod cli;
#[cfg(target_os = "macos")]
mod driver;
#[cfg(target_os = "macos")]
mod running_helper;

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    return cli::main();
    #[cfg(not(target_os = "macos"))]
    {
        use std::io::Write as _;
        // Nothing useful remains to do if stderr is gone.
        let _unheard = writeln!(std::io::stderr(), "capture-check runs on macOS only");
        std::process::ExitCode::SUCCESS
    }
}
