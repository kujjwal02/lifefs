//! One running `lifefs-capture record` or `lifefs-capture video` process: its stdin for commands,
//! a thread that reads its stdout, and a bounded close.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::helper_slot::HelperRole;
use crate::host_gauges::{HostGauges, ListedHelper};

/// The helper's stderr goes to this file beside the segments database. The helper logs to its
/// log folder, so this file has only a panic message or the log of a folder that did not open.
pub(crate) const STDERR_FILE_NAME: &str = "lifefs-capture-stderr.log";
/// Above this size the stderr file starts again.
const STDERR_LIMIT_BYTES: u64 = 4 * 1024 * 1024;
const EXIT_POLL: Duration = Duration::from_millis(50);

/// Where the helper writes its log and its panic dumps: the app's telemetry folders.
#[derive(Debug, Clone)]
pub struct HelperLogFolders {
    /// The helper writes `capture-<UTC date>.jsonl` here.
    pub log: PathBuf,
    /// A helper panic dumps its flight recorder into a new folder here.
    pub debug: PathBuf,
}

impl HelperLogFolders {
    /// The helper's flags for these folders. They are global, so they come before the
    /// subcommand.
    pub(crate) fn global_flags(&self) -> [&Path; 4] {
        [
            Path::new("--log-dir"),
            &self.log,
            Path::new("--debug-dir"),
            &self.debug,
        ]
    }
}

/// What the stdout thread hands over.
#[derive(Debug)]
pub(crate) enum HelperOutput {
    Line(String),
    /// Stdout closed: the helper exited or is exiting.
    Closed,
}

/// How a close ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HelperExit {
    /// It exited by itself with success, so its segment is closed.
    Clean,
    /// It exited with a failure, or was killed at the limit.
    Forced,
}

/// The helper's process. A clone lets `Supervisor::pause` kill it while the call thread is
/// busy and cannot.
#[derive(Clone)]
pub(crate) struct HelperProcess(Arc<Mutex<Child>>);

impl HelperProcess {
    fn child(&self) -> MutexGuard<'_, Child> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pid(&self) -> u32 {
        self.child().id()
    }

    fn try_wait(&self) -> std::io::Result<Option<ExitStatus>> {
        self.child().try_wait()
    }

    /// Kills the process and waits for it. A process that is gone stays gone.
    pub(crate) fn kill(&self) {
        kill(&mut self.child());
    }
}

pub(crate) struct Helper {
    process: HelperProcess,
    stdin: ChildStdin,
    next_seq: u64,
    /// Dropped with the `Helper`, after a close has waited for the exit.
    _listed: ListedHelper,
}

impl Helper {
    /// Starts the process. `on_output` runs on the stdout thread for each line and once at the
    /// end.
    pub(crate) fn spawn(
        helper: &Path,
        role: HelperRole,
        log_folders: &HelperLogFolders,
        stderr_log: &Path,
        host_gauges: &HostGauges,
        on_output: impl Fn(HelperOutput) + Send + 'static,
    ) -> std::io::Result<Self> {
        let mut child = Command::new(helper)
            .args(log_folders.global_flags())
            .arg(role.subcommand())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(open_stderr(stderr_log)?))
            .spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            kill(&mut child);
            return Err(std::io::Error::other("the helper has no stdin or stdout"));
        };
        let reader = std::thread::Builder::new()
            .name("capture-helper-stdout".to_owned())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    match line {
                        Ok(line) => on_output(HelperOutput::Line(line)),
                        Err(_) => break,
                    }
                }
                on_output(HelperOutput::Closed);
            });
        if let Err(error) = reader {
            kill(&mut child);
            return Err(error);
        }
        let listed = host_gauges.list_helper(child.id(), role);
        Ok(Self {
            process: HelperProcess(Arc::new(Mutex::new(child))),
            stdin,
            next_seq: 1,
            _listed: listed,
        })
    }

    pub(crate) fn pid(&self) -> u32 {
        self.process.pid()
    }

    pub(crate) fn process(&self) -> HelperProcess {
        self.process.clone()
    }

    /// Writes one command line.
    pub(crate) fn send<C: Serialize>(&mut self, command: &C) -> std::io::Result<()> {
        let line =
            capture_protocol::encode(self.next_seq, command).map_err(std::io::Error::other)?;
        self.next_seq += 1;
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()
    }

    /// Sends `stop`, the process's own stop command, then closes as `wait_closed` does.
    pub(crate) fn close<C: Serialize>(mut self, stop: &C, deadline: Instant) -> HelperExit {
        // A helper that cannot read the stop still sees its stdin close.
        if let Err(error) = self.send(stop) {
            tracing::debug!(exception.message = %error, "the helper took no stop command");
        }
        self.wait_closed(deadline)
    }

    /// Closes stdin and waits until `deadline` for the exit, then kills. For a helper that already
    /// has its stop, or has no segment to stop: a second stop is a bad command to it. When this
    /// returns the process is gone, so it writes nothing more.
    pub(crate) fn wait_closed(self, deadline: Instant) -> HelperExit {
        let Self { process, stdin, .. } = self;
        drop(stdin);
        loop {
            // The lock is held per poll only, so a pause can kill between two polls.
            match process.try_wait() {
                Ok(Some(status)) if status.success() => return HelperExit::Clean,
                Ok(Some(_)) => return HelperExit::Forced,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(EXIT_POLL),
                Ok(None) | Err(_) => {
                    process.kill();
                    return HelperExit::Forced;
                }
            }
        }
    }

    /// Kills the process and waits for it.
    pub(crate) fn kill(self) {
        self.process.kill();
    }
}

fn kill(child: &mut Child) {
    if let Err(error) = child.kill() {
        tracing::debug!(exception.message = %error, "the helper was gone before the kill");
    }
    wait_for_killed(child);
}

fn wait_for_killed(child: &mut Child) {
    if let Err(error) = child.wait() {
        tracing::warn!(exception.message = %error, "could not wait for the killed helper");
    }
}

pub(crate) fn open_stderr(path: &Path) -> std::io::Result<File> {
    let is_over_limit = std::fs::metadata(path).is_ok_and(|file| file.len() > STDERR_LIMIT_BYTES);
    OpenOptions::new()
        .create(true)
        .append(!is_over_limit)
        .write(true)
        .truncate(is_over_limit)
        .open(path)
}
