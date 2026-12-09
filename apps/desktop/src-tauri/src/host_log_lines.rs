//! Brings the native host's detector lines to the desktop's detectors. Chrome starts the host as
//! its own process, so its lines (`extension.connection`, `meet.port_held`, `meet.pages_away`,
//! `meet.health`, `call.captions`) never pass this process's tap. A thread follows the host's
//! daily log file and offers each new line to the tap, so the detector tick drains the host's
//! lines with the app's own, and a full tap drops and counts them alike.
//!
//! The thread polls the file rather than watch it: a stat of the held file costs less than a file
//! watcher's own thread and its day roll-over handling. It polls once a second while a call is
//! live on this Mac (`MacCalls`), which matches the tick that reads the tap, and every 5 s
//! otherwise. A call that opens wakes it at once, so the idle pace delays none of the call's lines.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use telemetry::Service;
use telemetry::log_follow::DailyLogFollower;

use crate::detectors::FirstReport;
use crate::mac_calls::{CallPresence, MacCallsFollower};

const fn poll_interval(presence: CallPresence) -> Duration {
    match presence {
        CallPresence::NoCall => Duration::from_secs(5),
        CallPresence::CallLive => Duration::from_secs(1),
    }
}

/// Follows the native host's log file in `log_dir` from its current end, on a thread of its own
/// so a slow disk never holds up the tick. Start it after the tap is installed.
pub fn start(log_dir: PathBuf, mac_calls: MacCallsFollower) {
    let spawned = std::thread::Builder::new()
        .name("host-log-lines".into())
        .spawn(move || follow(log_dir, mac_calls));
    if let Err(error) = spawned {
        tracing::error!(
            exception.message = %error,
            "the native host's log is not followed, so no Meet caption problem is detected"
        );
    }
}

fn follow(log_dir: PathBuf, mut mac_calls: MacCallsFollower) {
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
        // A change ends the wait early too: a call that opened has lines to read now.
        let next_read_at = Instant::now() + poll_interval(mac_calls.presence());
        mac_calls.wait_blocking(next_read_at);
    }
}
