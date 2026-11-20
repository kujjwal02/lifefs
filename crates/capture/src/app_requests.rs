//! What the helper does at the app's `dump_recorder` and `set_debug`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use telemetry::DumpReason;
use telemetry::debug_mode::DebugMode;

/// Sets the log file level from the app's `set_debug`. A value that is not a time turns debug
/// mode off: the app wrote it, so the next change corrects it.
pub(crate) fn follow_debug_mode(until: Option<&str>) {
    let mode =
        DebugMode::from_enabled_until(until, jiff::Timestamp::now()).unwrap_or_else(|error| {
            tracing::warn!(exception.message = %error, "set_debug.bad_until");
            DebugMode::Off
        });
    if let Some(switch) = crate::DEBUG_MODE_SWITCH.get() {
        switch.apply_now(mode);
    }
}

/// The dump threads still running, joined before the process ends.
static RECORDER_DUMPS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Dumps the flight recorder on its own thread: a dump writes up to 8 MB, which would stall the
/// recording loop past what its queues hold.
pub(crate) fn spawn_recorder_dump(path: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("recorder-dump".to_owned())
        .spawn(move || dump_recorder_to(&path));
    match spawned {
        Ok(dump) => keep_running_dump(dump),
        Err(error) => {
            tracing::warn!(exception.message = %error, "recorder.dump_thread_failed");
        }
    }
}

/// Writes the dump and logs how it went. The app hears nothing either way.
fn dump_recorder_to(path: &Path) {
    match telemetry::dump_recorder(path, DumpReason::AppRequest) {
        Ok(line_count) => log_recorder_dumped(path, line_count),
        Err(error) => log_recorder_dump_failed(path, &error),
    }
}

fn log_recorder_dumped(path: &Path, line_count: usize) {
    tracing::info!(
        file.path = %dump_name(path),
        recorder.line_count = line_count,
        "recorder.dumped"
    );
}

fn log_recorder_dump_failed(path: &Path, error: &dyn std::fmt::Display) {
    tracing::warn!(
        file.path = %dump_name(path),
        exception.message = %error,
        "recorder.dump_failed"
    );
}

/// Holds the dump thread for the join at exit, and forgets the ones that ended.
fn keep_running_dump(dump: JoinHandle<()>) {
    let mut dumps = RECORDER_DUMPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    dumps.retain(|running| !running.is_finished());
    dumps.push(dump);
}

/// Waits for the running dumps. The process ends after this, and a dump cut off there loses its
/// last lines.
pub(crate) fn join_recorder_dumps() {
    let dumps = std::mem::take(
        &mut *RECORDER_DUMPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
    for dump in dumps {
        if dump.join().is_err() {
            tracing::warn!("recorder.dump_panicked");
        }
    }
}

/// The dump's folder and file name. The full path holds the user's home folder.
fn dump_name(path: &Path) -> String {
    let file = path.file_name().unwrap_or_default().display();
    match path.parent().and_then(Path::file_name) {
        Some(folder) => format!("{}/{file}", folder.display()),
        None => file.to_string(),
    }
}
