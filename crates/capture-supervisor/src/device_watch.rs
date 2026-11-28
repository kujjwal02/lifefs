//! Ends a restart wait early when a device changes, as meeting-capture did
//! (`crates/app/src/call_capture.rs:1989-2009,2746` at `9ea7e3a`): a headset that reconnects
//! mid-call records again within seconds, not at the next 30 s try. The helper's
//! `await-device-change` watches Core Audio, so this crate links none.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::helper::{HelperLogFolders, open_stderr};
use crate::lifecycle::CaptureEvent;
use crate::restart_backoff::{AudioRestart, RestartPace};
use crate::run::{CallRun, Input};

/// After a device change, the wait before the restart: Bluetooth routes take this long to
/// settle.
const DEVICE_CHANGE_SETTLE: Duration = Duration::from_millis(1_500);
const WATCH_SUBCOMMAND: &str = "await-device-change";

/// The one line `await-device-change` prints.
#[derive(Deserialize)]
struct AwaitedChange {
    changed: bool,
}

/// What a watch needs to run the helper.
struct DeviceWatch {
    helper: PathBuf,
    log_folders: HelperLogFolders,
    stderr_log: PathBuf,
    limit: Duration,
}

impl CallRun {
    /// Watches for a device change through the wait of a late restart. A quick wait of 1 to 4 s
    /// gains at most the time past the settle, which is not worth a process. The watch exits by
    /// itself when the wait passes, so a pause or a stop leaves it to end; it records nothing,
    /// and its answer is then stale.
    pub(crate) fn watch_devices(&self, restart: AudioRestart) {
        match restart.pace {
            RestartPace::Quick => return,
            RestartPace::Late => {}
        }
        let watch = DeviceWatch {
            helper: self.shared.helper.clone(),
            log_folders: self.shared.helper_log_folders.clone(),
            stderr_log: self.shared.stderr_log.clone(),
            limit: restart.delay,
        };
        // The call's span, so the watch's lines carry the call's log id.
        let span = tracing::Span::current();
        // Every close and every spawn moves the generation, so it names this wait.
        let generation = self.generation;
        let inputs = self.inputs_from_helper.clone();
        let spawned = std::thread::Builder::new()
            .name("capture-device-watch".to_owned())
            .spawn(move || {
                let _entered = span.enter();
                if watch.await_change() {
                    // The call thread is gone when the call ended.
                    inputs.send(Input::DevicesChanged { generation }).ok();
                }
            });
        if let Err(error) = spawned {
            tracing::warn!(exception.message = %error, "could not watch for device changes");
        }
    }

    /// A device changed during the restart wait of `generation`: the restart runs after the
    /// settle, unless it is due sooner.
    pub(crate) fn devices_changed(&mut self, generation: u32) {
        if generation != self.generation {
            return;
        }
        if self.apply(CaptureEvent::DeviceChanged).is_ok() {
            self.deadline = self.deadline.min(Instant::now() + DEVICE_CHANGE_SETTLE);
            tracing::info!("a device changed; the capture helper restarts early");
        }
    }
}

impl DeviceWatch {
    /// Whether a device changed within the limit. False when the time ran out or the helper
    /// could not watch.
    fn await_change(&self) -> bool {
        let stderr = match open_stderr(&self.stderr_log) {
            Ok(file) => Stdio::from(file),
            Err(error) => {
                log_watch_failed(&error);
                return false;
            }
        };
        let output = Command::new(&self.helper)
            .args(self.log_folders.global_flags())
            .arg(WATCH_SUBCOMMAND)
            .arg("--seconds")
            .arg(self.limit.as_secs().to_string())
            .stdin(Stdio::null())
            .stderr(stderr)
            .output();
        match output {
            Ok(output) if output.status.success() => {
                match serde_json::from_slice::<AwaitedChange>(&output.stdout) {
                    Ok(awaited) => awaited.changed,
                    // A reply this build cannot read would turn off the early restart unseen.
                    Err(error) => {
                        log_watch_failed(&error);
                        false
                    }
                }
            }
            Ok(output) => {
                log_watch_failed(&output.status);
                false
            }
            Err(error) => {
                log_watch_failed(&error);
                false
            }
        }
    }
}

fn log_watch_failed(error: &dyn std::fmt::Display) {
    tracing::warn!(exception.message = %error, "the device watch failed");
}
