//! `postmaster.pid`, the lock Postgres keeps in its data folder. A server killed mid-run leaves
//! it behind, and the Postgres it started may still run. Postgres itself clears a lock whose
//! process is gone, but refuses to start while the lock names any live process, even one that
//! only reuses the old process id.

use std::path::Path;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const LOCK_FILE_NAME: &str = "postmaster.pid";
/// The server program's file name. Any program by this name on the data folder is a Postgres,
/// whichever install it came from.
const POSTGRES_PROGRAM: &str = "postgres";
/// Postgres records its start time a moment after the kernel does.
const START_TIME_SLACK_SECS: u64 = 5;

/// What the lock file says about the data folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lock {
    /// No lock, or one whose process is gone: Postgres handles that itself, after its own check
    /// for orphaned backends.
    Free,
    /// The file names no process id, or a live process that is not the Postgres that wrote it.
    Stale,
    /// A Postgres still runs on the data folder, left by a server that crashed.
    HeldByLeftover,
}

/// Reads the lock in `data_dir`. A live process counts as a leftover Postgres when its program
/// lies inside `install_dir` or is named `postgres`, and it started when the lock says.
///
/// # Errors
///
/// When the lock file cannot be read, names a live process whose program cannot be read, or
/// names a live Postgres with no start time. Then nothing is cleared or stopped: a guess could
/// start a second Postgres on the same data.
pub(crate) fn inspect(data_dir: &Path, install_dir: &Path) -> std::io::Result<Lock> {
    let lock_file = data_dir.join(LOCK_FILE_NAME);
    let text = match std::fs::read_to_string(&lock_file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Lock::Free),
        Err(error) => return Err(error),
    };
    // The first line is the postmaster's process id. A file cut short by the crash names none.
    let Some(pid) = text
        .lines()
        .next()
        .and_then(|line| line.trim().parse::<u32>().ok())
    else {
        return Ok(Lock::Stale);
    };
    let mut system = System::new().map_err(|error| std::io::Error::other(error.to_string()))?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let Some(process) = system.process(Pid::from_u32(pid)) else {
        return Ok(Lock::Free);
    };
    let Some(program) = process.exe() else {
        return Err(std::io::Error::other(format!(
            "{} names process {pid}, whose program cannot be read; stop that process, then \
             start the server again",
            lock_file.display()
        )));
    };
    let program = program
        .canonicalize()
        .unwrap_or_else(|_| program.to_path_buf());
    let install_dir = install_dir
        .canonicalize()
        .unwrap_or_else(|_| install_dir.to_path_buf());
    let is_postgres = program.starts_with(&install_dir)
        || program
            .file_name()
            .is_some_and(|name| name == POSTGRES_PROGRAM);
    // A process id the system gave out again names another process, which may be another
    // cluster's postmaster. Only the process that started when the lock says is ours.
    let started_then = match recorded_start_secs(&text) {
        Some(recorded) => recorded.abs_diff(process.start_time()) <= START_TIME_SLACK_SECS,
        // A Postgres with no start time to match may be ours: clearing its lock could start a
        // second postmaster on the same data.
        None if is_postgres => {
            return Err(std::io::Error::other(format!(
                "{} names Postgres process {pid} but no start time; stop that process, then \
                 start the server again",
                lock_file.display()
            )));
        }
        None => false,
    };
    Ok(if is_postgres && started_then {
        Lock::HeldByLeftover
    } else {
        Lock::Stale
    })
}

/// The postmaster's start time, in seconds since the epoch: the lock file's third line.
fn recorded_start_secs(text: &str) -> Option<u64> {
    text.lines().nth(2)?.trim().parse().ok()
}

/// Removes the stale lock, so Postgres starts.
///
/// # Errors
///
/// When the file is there and cannot be removed.
pub(crate) fn clear(data_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(data_dir.join(LOCK_FILE_NAME)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}
