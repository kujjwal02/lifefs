//! Recorder dumps at a call problem: when the detectors raise a problem, the app dumps its own
//! flight recorder into the call's dump folder and asks the call's capture helpers to dump
//! theirs. The recorders hold the DEBUG lines that the call's log at INFO does not.
//!
//! The app owns the dump folder: the helpers, the native host and the job host write into it
//! too, but only the app prunes it, at start and after each dump it writes.
//!
//! Behaviour from meeting-capture `crates/app/src/call_status.rs:1147-1153` at 9ea7e3a.

use std::sync::Arc;

use lifefs_detectors::{CallLogId, Change, HostOutput};
use tauri::{AppHandle, Manager as _};
use telemetry::DumpReason;
use tokio::sync::broadcast::error::RecvError;

use crate::app_dirs::AppDirs;
use crate::capture::CaptureDriver;
use crate::detectors::DetectorFeed;

/// Follows the detector feed for the app's life. Call it after `detectors::start`.
pub fn start(app: &AppHandle) {
    let outputs = app.state::<DetectorFeed>().subscribe();
    tauri::async_runtime::spawn(follow(app.clone(), outputs));
    // Reading every dump folder's size is file I/O.
    tauri::async_runtime::spawn_blocking(prune_dump_folders);
}

/// `AppDirs::crash_dumps` is the dump folder `lib.rs` gives telemetry's `init`. With no home
/// folder the app writes no dumps, so nothing is pruned.
fn prune_dump_folders() {
    if let Ok(dirs) = AppDirs::locate() {
        telemetry::prune_dump_folders(&dirs.crash_dumps());
    }
}

async fn follow(app: AppHandle, mut outputs: tokio::sync::broadcast::Receiver<Arc<HostOutput>>) {
    loop {
        match outputs.recv().await {
            Ok(output) => {
                for call_id in started_problem_calls(&output) {
                    dump_for_problem(&app, &call_id);
                }
            }
            // A missed output costs the dumps of its problems only; the next one dumps again.
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// The calls where a problem started in this output: a raise, or a change to another problem.
/// A call the detectors cannot name by its log id has no dump folder.
fn started_problem_calls(output: &HostOutput) -> Vec<CallLogId> {
    let mut calls: Vec<CallLogId> = Vec::new();
    for edge in &output.edges {
        let is_start = match edge.change {
            Change::Raised(_) | Change::Changed { .. } => true,
            Change::Cleared(_) => false,
        };
        if let Some(call_id) = edge.call_id.as_ref().filter(|_| is_start)
            && !calls.contains(call_id)
        {
            calls.push(call_id.clone());
        }
    }
    calls
}

/// The app's dump lands in `<dumps>/<log id>/`, the folder the helpers' dumps go to.
fn dump_for_problem(app: &AppHandle, call_id: &CallLogId) {
    let folder_name = call_id.as_str().to_owned();
    // A dump writes up to 8 MB, which does not belong on the async runtime.
    tauri::async_runtime::spawn_blocking(move || {
        // A dump that was written logs itself.
        if let Err(error) =
            telemetry::dump_recorder_in_dump_folder(&folder_name, DumpReason::CallProblem)
        {
            tracing::warn!(exception.message = %error, "recorder.dump_failed");
        }
        prune_dump_folders();
    });
    if let Some(driver) = app.try_state::<Arc<CaptureDriver>>() {
        driver.request_recorder_dumps(call_id.as_str());
    }
}
