//! One `lifefs-capture` server process: its spawn with the case's timetable, its stdin, its
//! report lines, and its stop.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::Context as _;

use crate::cases::HelperKind;

const STOP_WAIT: Duration = Duration::from_secs(10);
const EXIT_POLL: Duration = Duration::from_millis(100);
const INJECT_VARIABLE: &str = "LIFEFS_CAPTURE_INJECT";
const STDERR_FILE: &str = "lifefs-capture-stderr.log";

/// What the helper's stdout reader saw.
pub(crate) enum HelperEvent {
    Report(String),
    Exited,
}

/// The helper's stdin, while the driver still writes to it.
enum HelperStdin {
    Open(ChildStdin),
    /// The driver closed it, or the helper exited: an exit is expected from now on.
    Closed,
}

pub(crate) struct RunningHelper {
    child: Child,
    stdin: HelperStdin,
    pub(crate) events: Receiver<HelperEvent>,
    seq: u64,
}

/// What one helper start needs.
pub(crate) struct HelperLaunch<'a> {
    pub helper_path: &'a Path,
    pub kind: HelperKind,
    pub timetable: &'a str,
    pub log_dir: &'a Path,
    pub debug_dir: &'a Path,
}

impl RunningHelper {
    /// Starts the helper with the timetable in its environment, and a thread that hands each
    /// stdout line over.
    ///
    /// # Errors
    ///
    /// Fails when the stderr file cannot open or the helper cannot start.
    pub(crate) fn spawn(launch: &HelperLaunch<'_>) -> anyhow::Result<Self> {
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(launch.log_dir.join(STDERR_FILE))
            .context("could not open the helper's stderr file")?;
        let mut child = Command::new(launch.helper_path)
            .arg("--log-dir")
            .arg(launch.log_dir)
            .arg("--debug-dir")
            .arg(launch.debug_dir)
            .arg(launch.kind.subcommand())
            .env(INJECT_VARIABLE, launch.timetable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .with_context(|| format!("could not start {}", launch.helper_path.display()))?;
        let stdout = child.stdout.take().context("the helper has no stdout")?;
        let stdin = child.stdin.take().context("the helper has no stdin")?;
        let (sender, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("helper-stdout".to_owned())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if sender.send(HelperEvent::Report(line)).is_err() {
                        return;
                    }
                }
                let _unheard = sender.send(HelperEvent::Exited);
            })
            .context("could not start the helper's stdout reader")?;
        Ok(Self {
            child,
            stdin: HelperStdin::Open(stdin),
            events,
            seq: 0,
        })
    }

    /// Writes one command line.
    ///
    /// # Errors
    ///
    /// Fails when stdin is closed or the write fails.
    pub(crate) fn send<M: serde::Serialize>(&mut self, message: &M) -> anyhow::Result<()> {
        let HelperStdin::Open(stdin) = &mut self.stdin else {
            anyhow::bail!("the helper's stdin is closed");
        };
        self.seq += 1;
        let line = capture_protocol::encode(self.seq, message)?;
        writeln!(stdin, "{line}")?;
        stdin.flush()?;
        Ok(())
    }

    /// Whether the helper still runs and the driver may still write to it.
    pub(crate) fn is_serving(&mut self) -> bool {
        matches!(self.stdin, HelperStdin::Open(_)) && matches!(self.child.try_wait(), Ok(None))
    }

    /// Reaps an exit the reader saw. `Some` holds why it failed when the driver did not
    /// expect it.
    pub(crate) fn take_exit(&mut self) -> Option<String> {
        let status = self.child.wait();
        match std::mem::replace(&mut self.stdin, HelperStdin::Closed) {
            HelperStdin::Closed => None,
            HelperStdin::Open(_) => Some(match status {
                Ok(status) => format!("the helper exited: {status}"),
                Err(error) => format!("could not read the helper's exit: {error}"),
            }),
        }
    }

    /// Closes stdin and waits for the exit; kills a helper that hangs.
    pub(crate) fn wait_for_exit(&mut self) {
        self.stdin = HelperStdin::Closed;
        let deadline = Instant::now() + STOP_WAIT;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(EXIT_POLL);
        }
        tracing::warn!("the helper did not exit after stop; killing it");
        let _killed = self.child.kill();
        let _reaped = self.child.wait();
    }
}
