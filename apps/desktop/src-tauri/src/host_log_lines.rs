//! Brings the native host's detector lines to the desktop's detectors. Chrome starts the host as
//! its own process, so its lines (`extension.connection`, `meet.port_held`, `meet.pages_away`,
//! `meet.health`, `call.captions`) never pass this process's tap. A thread follows the host's
//! daily log file and offers each new line to the tap, so the detector tick drains the host's
//! lines with the app's own, and a full tap drops and counts them alike.
//!
//! The thread polls the file rather than watch it: the tick that reads the tap runs once a
//! second, so a half-second poll adds no delay a watcher would save, and a stat costs less than
//! a file watcher's own thread and its day roll-over handling.

use std::path::PathBuf;
use std::time::Duration;

use jiff::Timestamp;
use telemetry::Service;
use telemetry::log_follow::DailyLogFollower;

use crate::detectors::FirstReport;

const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Follows the native host's log file in `log_dir` from its current end, on a thread of its own
/// so a slow disk never holds up the tick. Start it after the tap is installed.
pub fn start(log_dir: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("host-log-lines".into())
        .spawn(move || follow(log_dir));
    if let Err(error) = spawned {
        tracing::error!(
            exception.message = %error,
            "the native host's log is not followed, so no Meet caption problem is detected"
        );
    }
}

fn follow(log_dir: PathBuf) {
    let mut follower = DailyLogFollower::from_end(log_dir, Service::NativeHost, Timestamp::now());
    let mut read_failure = FirstReport::default();
    loop {
        match follower.read_new_lines(Timestamp::now()) {
            Ok(lines) => lines
                .into_iter()
                .for_each(|line| telemetry::offer_line(&line)),
            Err(error) => {
                if read_failure.take() {
                    tracing::warn!(
                        exception.message = %error,
                        "the native host's log did not read; later failures are not logged"
                    );
                }
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}
