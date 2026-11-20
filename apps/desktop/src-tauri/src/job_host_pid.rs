//! The job host left by an app that crashed. The keeper writes the pid of each host it spawns to
//! a file, and the next app start ends that process before it spawns its own, so two hosts never
//! work one queue. `std::process::Child` cannot reach a process of an earlier run, and macOS has
//! no parent-death signal, so the pid file is the link between runs.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A host closes its job in well under this after `SIGTERM`.
const TERM_WAIT: Duration = Duration::from_secs(5);
const TERM_CHECK_EVERY: Duration = Duration::from_millis(100);

/// The pid file next to the job queue.
#[must_use]
pub(crate) fn pid_file(queue: &Path) -> PathBuf {
    queue.with_extension("host.pid")
}

/// Records the spawned host's pid.
pub(crate) fn record(pid_file: &Path, pid: u32) {
    if std::fs::write(pid_file, pid.to_string()).is_err() {
        crate::log::warn(
            "jobs.pid_write_failed",
            "could not record the job host's pid; a crash would leave it running",
        );
    }
}

/// Ends the host an earlier app run left running, if the recorded pid is still that binary.
/// A pid the OS gave to another program is left alone.
pub(crate) fn end_left_over(pid_file: &Path, binary: &Path) {
    let Some(pid) = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw)
    else {
        return;
    };
    if !runs_binary(pid, binary) {
        return;
    }
    crate::log::warn(
        "jobs.host_left_over",
        "a job host from an earlier run is still running; ending it",
    );
    if rustix::process::kill_process(pid, rustix::process::Signal::TERM).is_err() {
        return;
    }
    let deadline = Instant::now() + TERM_WAIT;
    while runs_binary(pid, binary) {
        if Instant::now() >= deadline {
            // The host did not close in time; a second host must not start beside it.
            rustix::process::kill_process(pid, rustix::process::Signal::KILL).ok();
            return;
        }
        std::thread::sleep(TERM_CHECK_EVERY);
    }
}

/// Whether `pid` runs `binary`. `ps` prints a macOS process's executable path for `comm`; no
/// workspace crate reads another process's path without unsafe code.
fn runs_binary(pid: rustix::process::Pid, binary: &Path) -> bool {
    Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.as_raw_nonzero().to_string()])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .is_some_and(|output| {
            String::from_utf8_lossy(&output.stdout).trim() == binary.to_string_lossy()
        })
}
