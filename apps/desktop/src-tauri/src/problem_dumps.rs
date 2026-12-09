//! Recorder dumps at a call problem: when the detectors raise a problem, the app dumps its own
//! flight recorder into the call's dump folder and asks the call's capture helpers to dump
//! theirs. The recorders hold the DEBUG lines that the call's log at INFO does not.
//!
//! A problem that flaps would dump at each raise, so one call dumps at most once per problem code
//! per `DUMP_SPACING`. The recorder keeps 10 min of lines, so a later dump in that minute adds
//! little.
//!
//! The app owns the dump folder: the helpers, the native host and the job host write into it
//! too, but only the app prunes it: at start, when a call with a problem ends, and hourly. The
//! prune reads every file's size, so it does not run per dump.
//!
//! Behaviour from meeting-capture `crates/app/src/call_status.rs:1147-1153` at 9ea7e3a.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lifefs_detectors::{CallLogId, CallPhase, Change, HostOutput, Problem, TraceKey};
use tauri::{AppHandle, Manager as _};
use telemetry::DumpReason;
use tokio::sync::broadcast::error::RecvError;

use crate::capture::CaptureDriver;
use crate::detectors::DetectorFeed;

/// The least time between two dumps of one call for one problem code.
const DUMP_SPACING: Duration = Duration::from_secs(60);
const PRUNE_EVERY: Duration = Duration::from_hours(1);

/// When each call last dumped for each problem code.
#[derive(Default)]
struct DumpBook {
    last_dumped: HashMap<(CallLogId, Problem), Instant>,
}

/// Whether a problem's dump may be written now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DumpDue {
    Due,
    Spaced,
}

fn dump_due(last_dumped: Option<Instant>, now: Instant) -> DumpDue {
    match last_dumped {
        Some(at) if now.saturating_duration_since(at) < DUMP_SPACING => DumpDue::Spaced,
        Some(_) | None => DumpDue::Due,
    }
}

impl DumpBook {
    /// The calls of `started` that dump now, each once, and marks their problems dumped.
    fn take_due(&mut self, started: Vec<(CallLogId, Problem)>, now: Instant) -> Vec<CallLogId> {
        let mut due_calls: Vec<CallLogId> = Vec::new();
        for (call_id, problem) in started {
            let key = (call_id, problem);
            match dump_due(self.last_dumped.get(&key).copied(), now) {
                DumpDue::Due => {
                    self.last_dumped.insert(key.clone(), now);
                    if !due_calls.contains(&key.0) {
                        due_calls.push(key.0);
                    }
                }
                DumpDue::Spaced => {}
            }
        }
        due_calls
    }

    /// Drops the entries whose spacing is over, so the book stays as small as the last minute.
    fn forget_spaced(&mut self, now: Instant) {
        self.last_dumped
            .retain(|_, at| dump_due(Some(*at), now) == DumpDue::Spaced);
    }
}

/// Follows the detector feed for the app's life. Call it after `detectors::start`.
pub fn start(app: &AppHandle) {
    let outputs = app.state::<DetectorFeed>().subscribe();
    tauri::async_runtime::spawn(follow(app.clone(), outputs));
    spawn_prune();
}

async fn follow(app: AppHandle, mut outputs: tokio::sync::broadcast::Receiver<Arc<HostOutput>>) {
    let mut book = DumpBook::default();
    let mut hourly = tokio::time::interval_at(
        tokio::time::Instant::now() + PRUNE_EVERY,
        PRUNE_EVERY,
    );
    hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = hourly.tick() => {
                book.forget_spaced(Instant::now());
                spawn_prune();
            }
            output = outputs.recv() => match output {
                Ok(output) => take_output(&app, &mut book, &output),
                // A missed output costs the dumps of its problems only; the next one dumps again.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
    }
}

fn take_output(app: &AppHandle, book: &mut DumpBook, output: &HostOutput) {
    for call_id in book.take_due(started_problems(output), Instant::now()) {
        dump_for_problem(app, &call_id);
    }
    if has_call_ended(app, output) {
        book.forget_spaced(Instant::now());
        spawn_prune();
    }
}

/// The problems that started in this output, by call: a raise, or a change to another problem.
/// A call the detectors cannot name by its log id has no dump folder.
fn started_problems(output: &HostOutput) -> Vec<(CallLogId, Problem)> {
    output
        .edges
        .iter()
        .filter_map(|edge| {
            let problem = match edge.change {
                Change::Raised(problem) | Change::Changed { to: problem, .. } => problem,
                Change::Cleared(_) => return None,
            };
            Some((edge.call_id.clone()?, problem))
        })
        .collect()
}

/// Whether a call's problems cleared because the call ended. A call that ends with no problem
/// open sends no output; it wrote no problem dump, and the hourly prune covers its folder.
fn has_call_ended(app: &AppHandle, output: &HostOutput) -> bool {
    let feed = app.state::<DetectorFeed>();
    let mut cleared_calls: Vec<&TraceKey> = Vec::new();
    for edge in &output.edges {
        match edge.change {
            Change::Cleared(_) if !cleared_calls.contains(&&edge.call) => {
                cleared_calls.push(&edge.call);
            }
            Change::Cleared(_) | Change::Raised(_) | Change::Changed { .. } => {}
        }
    }
    cleared_calls.into_iter().any(|call| {
        feed.snapshot(call)
            .is_some_and(|snapshot| match snapshot.phase {
                CallPhase::Ended { .. } => true,
                CallPhase::Open => false,
            })
    })
}

/// Reading every dump folder's size is file I/O, which does not belong on the async runtime.
fn spawn_prune() {
    tauri::async_runtime::spawn_blocking(telemetry::prune_own_dump_folder);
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
    });
    if let Some(driver) = app.try_state::<Arc<CaptureDriver>>() {
        driver.request_recorder_dumps(call_id.as_str());
    }
}
