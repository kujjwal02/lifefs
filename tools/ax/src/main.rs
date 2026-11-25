//! `lifefs-ax`: the live harness's hands in another app. It finds a control by its DOM id, its
//! description or its title, starting from one window of the app, and presses it, reads it or
//! waits for it. Every answer is one JSON line on stdout; the exit code is 0 when the control
//! was found (or was gone, for `wait --gone`), 1 when it was not, 2 on a usage or system error.
//!
//! An `osascript` walk of `entire contents` sends one Apple Event per attribute, which took 40 to 77 s
//! a press on Slack. This tool reads five attributes per element in one message and stops at
//! the first match.

mod command;
#[cfg(target_os = "macos")]
mod look;
#[cfg(target_os = "macos")]
mod run;
mod selector;
#[cfg(target_os = "macos")]
mod walk;

use std::io::Write as _;
use std::process::ExitCode;

use clap::Parser as _;

fn main() -> ExitCode {
    let cli = command::Cli::parse();
    let answer = answer(&cli);
    // A closed stdout leaves nobody to read the answer.
    let _written = writeln!(std::io::stdout().lock(), "{}", answer.line);
    answer.exit
}

pub struct Answer {
    pub line: serde_json::Value,
    pub exit: ExitCode,
}

#[cfg(target_os = "macos")]
fn answer(cli: &command::Cli) -> Answer {
    // AppKit hands back autoreleased objects, and this thread has no run loop to drain them.
    objc2::rc::autoreleasepool(|_| run::run(cli))
}

#[cfg(not(target_os = "macos"))]
fn answer(_cli: &command::Cli) -> Answer {
    Answer {
        line: serde_json::json!({"error": "lifefs-ax runs on macOS only"}),
        exit: ExitCode::from(2),
    }
}
