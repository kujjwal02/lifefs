//! Dumps of this process's own flight recorder into a call's dump folder: the supervisor runs
//! inside the app, so its recorder holds the app's DEBUG lines that led to a helper failure.
//! Behaviour from meeting-capture `crates/app/src/call_capture.rs:1973-1976` at 9ea7e3a.

use std::path::PathBuf;

use telemetry::DumpReason;

/// Dumps the recorder into `folder` on its own thread: a dump writes up to 8 MB, which would
/// stall the call thread past what the helper's queues hold.
pub(crate) fn dump_in_background(folder: PathBuf, reason: DumpReason) {
    let spawned = std::thread::Builder::new()
        .name("recorder-dump".to_owned())
        .spawn(move || {
            // `dump_recorder_into` logs the dump it wrote.
            if let Err(error) = telemetry::dump_recorder_into(&folder, reason) {
                tracing::warn!(exception.message = %error, "recorder.dump_failed");
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(exception.message = %error, "recorder.dump_thread_failed");
    }
}

impl crate::run::CallRun {
    /// Dumps the app's recorder into the call's dump folder, next to the helpers' dumps.
    pub(crate) fn dump_own_recorder(&self, reason: DumpReason) {
        dump_in_background(
            self.shared.helper_log_folders.debug.join(&self.log_id),
            reason,
        );
    }
}
