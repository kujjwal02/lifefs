//! Keeps the desktop job host running: spawns `lifefs-jobs`, starts it again when it exits, and
//! stops it when the app quits. A host left by an app that crashed sees its stdin close and
//! exits on its own; a new host waits for the queue's host lock until it has. The host
//! transcribes finished calls; a crash there must not take the app down, which is why it is
//! its own process (decision D3). The host's lifecycle is `JobHost` in `job_host`.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lifefs_device_token::DeviceTokenSource;
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::job_host::{JobHost, JobHostEvent, RefusedHostEvent, event_name, name};
use crate::sibling_binary::{self, SiblingBinary};

const EXIT_CHECK_EVERY: Duration = Duration::from_secs(1);
/// The host writes one queue row before it exits, and SQLite waits up to 5 s for the queue
/// lock; this covers that wait and bounds a host stuck in native code.
const STOP_WAIT: Duration = Duration::from_secs(6);
const STOP_CHECK_EVERY: Duration = Duration::from_millis(50);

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
    queue: PathBuf,
    outbox: PathBuf,
    models: PathBuf,
    server: String,
    device_token: DeviceTokenSource,
    desktop_settings: PathBuf,
    data_dir: PathBuf,
    logs: PathBuf,
    crash_dumps: PathBuf,
}

/// Starts the keeper thread and the owner watch. With no binary or no token file path,
/// transcription on this Mac is off and the rest of the app runs.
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
            let process = keeper.state::<JobHostProcess>();
            while process.advance(&arguments) {
                std::thread::sleep(EXIT_CHECK_EVERY);
            }
        });
    if spawned.is_err() {
        crate::log::error("jobs.keeper_failed", "could not start the job host keeper");
    }
    tauri::async_runtime::spawn(crate::call_job_watch::run(app.clone()));
}

fn host_arguments(app: &AppHandle) -> Option<HostArguments> {
    let Ok(binary) = sibling_binary::locate(SiblingBinary::JobHost) else {
        crate::log::error(
            "jobs.host_missing",
            "the lifefs-jobs binary was not found, so calls are not transcribed on this Mac",
        );
        return None;
    };
    let state = app.state::<DesktopState>();
    let Some(device_token) = state.server().device_token_source() else {
        crate::log::error(
            "jobs.no_token_path",
            "no token folder or Keychain token, so no job host",
        );
        return None;
    };
    let dirs = state.dirs();
    Some(HostArguments {
        binary,
        queue: dirs.desktop_jobs(),
        outbox: dirs.outbox(),
        models: dirs.models(),
        server: state.server().base_url().to_string(),
        device_token,
        desktop_settings: dirs.desktop_settings(),
        data_dir: dirs.data_dir().to_path_buf(),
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
            held.state = transition(held.state, event);
        }
        true
    }

    /// Stops the host, for the app's quit: closes its stdin, so it queues its running job again
    /// and exits, then waits up to `STOP_WAIT` before it kills it.
    pub fn close(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.state = transition(held.state, JobHostEvent::AppQuit);
        if let Some(mut child) = held.child.take() {
            drop(child.stdin.take());
            let deadline = Instant::now() + STOP_WAIT;
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(STOP_CHECK_EVERY);
            }
            // An error means it already exited.
            child.kill().ok();
            child.wait().ok();
        }
    }
}

/// Starts the host. A token from the Keychain goes as the first line on stdin, never in an
/// argument or a file.
fn spawn(arguments: &HostArguments) -> std::io::Result<Child> {
    let mut command = Command::new(&arguments.binary);
    match &arguments.device_token {
        DeviceTokenSource::File(file) => command.arg("--device-token-file").arg(file.path()),
        DeviceTokenSource::Given(_) => command.arg("--device-token-on-stdin"),
    };
    let mut child = command
        .arg("--queue")
        .arg(&arguments.queue)
        .arg("--outbox")
        .arg(&arguments.outbox)
        .arg("--models")
        .arg(&arguments.models)
        .arg("--server")
        .arg(&arguments.server)
        .arg("--desktop-settings")
        .arg(&arguments.desktop_settings)
        .arg("--data-dir")
        .arg(&arguments.data_dir)
        .arg("--stop-when-stdin-closes")
        .arg("--log-dir")
        .arg(&arguments.logs)
        .arg("--debug-dir")
        .arg(&arguments.crash_dumps)
        // The pipe closes at quit and when this process dies, crash included. The host then
        // queues its running job again as not interrupted, and exits.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let DeviceTokenSource::Given(token) = &arguments.device_token
        && let Some(stdin) = child.stdin.as_mut()
    {
        let handed = writeln!(stdin, "{}", token.reveal()).and_then(|()| stdin.flush());
        if let Err(error) = handed {
            child.kill().ok();
            child.wait().ok();
            return Err(error);
        }
    }
    Ok(child)
}

/// Steps the host's state and logs the change. A refused event keeps the state.
fn transition(from: JobHost, event: JobHostEvent) -> JobHost {
    match from.step(event) {
        Ok(to) => {
            log_changed(from, to);
            to
        }
        Err(refused) => {
            log_refused(refused);
            from
        }
    }
}

fn log_changed(from: JobHost, to: JobHost) {
    tracing::info!(
        lifecycle.name = "job_host",
        lifecycle.from = name(from),
        lifecycle.to = name(to),
        "the job host changed state"
    );
}

fn log_refused(refused: RefusedHostEvent) {
    tracing::warn!(
        lifecycle.name = "job_host",
        lifecycle.from = name(refused.from),
        lifecycle.event = event_name(refused.event),
        error.kind = "lifecycle.refused",
        "the job host state refused an event"
    );
}
