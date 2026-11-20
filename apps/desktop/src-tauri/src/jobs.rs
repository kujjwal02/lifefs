//! Keeps the desktop job host running: spawns `lifefs-jobs`, starts it again when it exits, and
//! kills it when the app quits. A host an earlier run left after a crash is ended first. The host transcribes finished calls; a crash there must not take
//! the app down, which is why it is its own process (decision D3).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lifefs_desktop_jobs::{DesktopJob, DesktopJobQueue, JobFailure};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::commands::CommandError;
use crate::job_host_pid;
use crate::sibling_binary::{self, SiblingBinary};

const EXIT_CHECK_EVERY: Duration = Duration::from_secs(1);
/// A host that ran this long was healthy, so its next restart is quick again.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
const LONGEST_WAIT_SECS: u64 = 60;

/// The job host process as the app sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobHost {
    /// Due to be spawned now.
    Due {
        failed_starts: u8,
    },
    Running {
        failed_starts: u8,
        since: Instant,
    },
    /// Exited or failed to spawn; spawned again at `until`.
    Waiting {
        failed_starts: u8,
        until: Instant,
    },
    /// The app is quitting. Nothing is spawned again.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobHostEvent {
    Spawned { at: Instant },
    SpawnFailed { at: Instant },
    Exited { at: Instant },
    WaitEnded,
    AppQuit,
}

impl JobHost {
    /// The next state. An event that does not apply keeps the state.
    #[must_use]
    pub fn step(self, event: JobHostEvent) -> Self {
        match (self, event) {
            (_, JobHostEvent::AppQuit) => Self::Closed,
            (Self::Due { failed_starts }, JobHostEvent::Spawned { at }) => Self::Running {
                failed_starts,
                since: at,
            },
            (Self::Due { failed_starts }, JobHostEvent::SpawnFailed { at }) => {
                waiting(failed_starts, at)
            }
            (
                Self::Running {
                    failed_starts,
                    since,
                },
                JobHostEvent::Exited { at },
            ) => {
                let was_healthy = at.duration_since(since) >= HEALTHY_AFTER;
                waiting(if was_healthy { 0 } else { failed_starts }, at)
            }
            (Self::Waiting { failed_starts, .. }, JobHostEvent::WaitEnded) => {
                Self::Due { failed_starts }
            }
            (
                state @ (Self::Due { .. }
                | Self::Running { .. }
                | Self::Waiting { .. }
                | Self::Closed),
                JobHostEvent::Spawned { .. }
                | JobHostEvent::SpawnFailed { .. }
                | JobHostEvent::Exited { .. }
                | JobHostEvent::WaitEnded,
            ) => state,
        }
    }
}

/// 1, 2, 4 s and on, to a minute.
fn waiting(failed_starts: u8, at: Instant) -> JobHost {
    let wait_secs = 1_u64
        .checked_shl(u32::from(failed_starts))
        .map_or(LONGEST_WAIT_SECS, |secs| secs.min(LONGEST_WAIT_SECS));
    JobHost::Waiting {
        failed_starts: failed_starts.saturating_add(1),
        until: at + Duration::from_secs(wait_secs),
    }
}

/// The running child, so the app's quit can kill it.
pub struct JobHostProcess {
    held: Mutex<Held>,
}

struct Held {
    state: JobHost,
    child: Option<Child>,
}

struct HostArguments {
    binary: PathBuf,
    pid_file: PathBuf,
    queue: PathBuf,
    outbox: PathBuf,
    models: PathBuf,
    server: String,
    device_token_file: PathBuf,
    logs: PathBuf,
    crash_dumps: PathBuf,
}

/// Starts the keeper thread. With no binary or no token file path, transcription on this Mac is
/// off and the rest of the app runs.
pub fn start(app: &AppHandle) {
    let Some(arguments) = host_arguments(app) else {
        return;
    };
    app.manage(JobHostProcess {
        held: Mutex::new(Held {
            state: JobHost::Due { failed_starts: 0 },
            child: None,
        }),
    });
    let keeper = app.clone();
    let spawned = std::thread::Builder::new()
        .name("job-host-keeper".to_owned())
        .spawn(move || {
            job_host_pid::end_left_over(&arguments.pid_file, &arguments.binary);
            let process = keeper.state::<JobHostProcess>();
            while process.advance(&arguments) {
                std::thread::sleep(EXIT_CHECK_EVERY);
            }
        });
    if spawned.is_err() {
        crate::log::error("jobs.keeper_failed", "could not start the job host keeper");
    }
}

fn host_arguments(app: &AppHandle) -> Option<HostArguments> {
    let Ok(binary) = sibling_binary::locate(SiblingBinary::JobHost) else {
        crate::log::error(
            "jobs.host_missing",
            "the lifefs-jobs binary was not found, so calls are not transcribed on this Mac",
        );
        return None;
    };
    let Some(device_token_file) = crate::device_token::token_path() else {
        crate::log::error("jobs.no_token_path", "no home folder, so no job host");
        return None;
    };
    let state = app.state::<DesktopState>();
    let dirs = state.dirs();
    Some(HostArguments {
        binary,
        pid_file: job_host_pid::pid_file(&dirs.desktop_jobs()),
        queue: dirs.desktop_jobs(),
        outbox: dirs.outbox(),
        models: dirs.speech_models(),
        server: state.server().base_url().to_string(),
        device_token_file,
        logs: dirs.logs(),
        crash_dumps: dirs.crash_dumps(),
    })
}

impl JobHostProcess {
    /// One pass of the keeper. `false` once the app quits.
    fn advance(&self, arguments: &HostArguments) -> bool {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let event = match held.state {
            JobHost::Closed => return false,
            JobHost::Due { .. } => {
                if let Ok(child) = spawn(arguments) {
                    job_host_pid::record(&arguments.pid_file, child.id());
                    held.child = Some(child);
                    Some(JobHostEvent::Spawned { at: now })
                } else {
                    crate::log::error("jobs.spawn_failed", "could not spawn the job host");
                    Some(JobHostEvent::SpawnFailed { at: now })
                }
            }
            JobHost::Running { .. } => {
                let is_running = matches!(held.child.as_mut().map(Child::try_wait), Some(Ok(None)));
                if is_running {
                    None
                } else {
                    // A child that cannot be polled is treated as gone, so a new one starts.
                    held.child = None;
                    crate::log::warn("jobs.host_exited", "the job host exited; starting it again");
                    Some(JobHostEvent::Exited { at: now })
                }
            }
            JobHost::Waiting { until, .. } => (now >= until).then_some(JobHostEvent::WaitEnded),
        };
        if let Some(event) = event {
            let from = held.state;
            held.state = from.step(event);
            log_transition(from, held.state);
        }
        true
    }

    /// Kills the host, for the app's quit. A job it was running resumes at the next start.
    pub fn close(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.state = held.state.step(JobHostEvent::AppQuit);
        if let Some(mut child) = held.child.take() {
            // An error means it already exited.
            child.kill().ok();
            child.wait().ok();
        }
    }
}

fn spawn(arguments: &HostArguments) -> std::io::Result<Child> {
    Command::new(&arguments.binary)
        .arg("--queue")
        .arg(&arguments.queue)
        .arg("--outbox")
        .arg(&arguments.outbox)
        .arg("--models")
        .arg(&arguments.models)
        .arg("--server")
        .arg(&arguments.server)
        .arg("--device-token-file")
        .arg(&arguments.device_token_file)
        .arg("--log-dir")
        .arg(&arguments.logs)
        .arg("--debug-dir")
        .arg(&arguments.crash_dumps)
        // The pipe closes when this process dies, crash included, so the host can see its
        // parent is gone.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

const fn name(state: JobHost) -> &'static str {
    match state {
        JobHost::Due { .. } => "due",
        JobHost::Running { .. } => "running",
        JobHost::Waiting { .. } => "waiting",
        JobHost::Closed => "closed",
    }
}

fn log_transition(from: JobHost, to: JobHost) {
    tracing::info!(
        lifecycle.name = "job_host",
        lifecycle.from = name(from),
        lifecycle.to = name(to),
        "the job host changed state"
    );
}

/// One call's job as the job list shows it.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct CallJob {
    pub call_key: String,
    pub folder: String,
    pub progress: CallJobProgress,
    /// UTC, RFC 3339. The webview shows it in IST.
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallJobProgress {
    Queued,
    Running,
    WaitingRetry,
    Done,
    Failed { reason: CallJobFailure },
}

#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CallJobFailure {
    Refused,
    Local,
    ModelNotInstalled,
    RetriesSpent,
}

/// Every call job on this Mac, oldest first.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn list_call_jobs(app: AppHandle) -> Result<Vec<CallJob>, CommandError> {
    let listed = open_queue(&app)?
        .list_jobs()
        .map_err(|error| CommandError::new(format!("The job list could not be read: {error}")))?;
    Ok(listed
        .into_iter()
        .map(|job| CallJob {
            call_key: job.call_key,
            folder: job.folder.display().to_string(),
            progress: progress_of(&job.state),
            updated_at: job.updated_at,
        })
        .collect())
}

/// Queues the failed job of `folder` again. Finished steps are not repeated.
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)] // Tauri hands commands their arguments by value.
pub fn requeue_call_job(app: AppHandle, folder: String) -> Result<(), CommandError> {
    open_queue(&app)?
        .requeue_failed(std::path::Path::new(&folder))
        .map_err(|error| CommandError::new(format!("The job could not be queued again: {error}")))
}

// SQLite opens the file in under a millisecond, so a command holds no queue of its own.
fn open_queue(app: &AppHandle) -> Result<DesktopJobQueue, CommandError> {
    let queue_file = app.state::<DesktopState>().dirs().desktop_jobs();
    DesktopJobQueue::open(&queue_file)
        .map_err(|error| CommandError::new(format!("The job queue could not be opened: {error}")))
}

const fn progress_of(state: &DesktopJob) -> CallJobProgress {
    match state {
        DesktopJob::Queued { .. } => CallJobProgress::Queued,
        DesktopJob::Running { .. } => CallJobProgress::Running,
        DesktopJob::WaitingRetry { .. } => CallJobProgress::WaitingRetry,
        DesktopJob::Done => CallJobProgress::Done,
        DesktopJob::Failed { failure } => CallJobProgress::Failed {
            reason: match failure {
                JobFailure::Refused => CallJobFailure::Refused,
                JobFailure::Local => CallJobFailure::Local,
                JobFailure::ModelNotInstalled => CallJobFailure::ModelNotInstalled,
                JobFailure::RetriesSpent => CallJobFailure::RetriesSpent,
            },
        },
    }
}
