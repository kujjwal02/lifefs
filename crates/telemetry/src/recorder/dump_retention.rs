//! The retention of a process's dump folder: one folder per call, failed job or panic, each
//! holding recorder dumps and, for a call, its metrics. The process that owns the dump folder
//! prunes it at start and then on its own schedule: the desktop when a call with a problem ends
//! and hourly, the server after each failed job it dumps.
//!
//! A folder last written more than 14 days ago is deleted. Past 1 GB in all, the folders last
//! written longest ago are deleted until the rest fit, except those written in the last day: a
//! live call or a retried job may still write there, and its dump is the newest evidence.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::private_file::redacted_path;

/// As long as the daily log files are kept, so a dump outlives none of the lines around it.
const KEPT_FOR: Duration = Duration::from_hours(14 * 24);
/// A call folder holds up to 50 MB of metrics and 32 MB per recorder, so this keeps at least
/// ten problem calls.
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
/// A folder written this recently is never evicted for size.
const RECENT_FOR: Duration = Duration::from_hours(24);

/// One folder under the dump folder, as the prune measured it.
struct DumpFolder {
    path: PathBuf,
    bytes: u64,
    last_written: SystemTime,
}

/// Deletes the folders under `dump_dir` that the retention no longer keeps, and logs each one.
/// Plain files at the top are left alone. A folder whose times cannot be read is kept.
pub fn prune_dump_folders(dump_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dump_dir) else {
        return;
    };
    let mut folders: Vec<DumpFolder> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| measure(entry.path()))
        .collect();
    folders.sort_by_key(|folder| folder.last_written);
    let now = SystemTime::now();
    let expired_before = now.checked_sub(KEPT_FOR);
    let recent_since = now.checked_sub(RECENT_FOR);
    let mut bytes_kept: u64 = folders.iter().map(|folder| folder.bytes).sum();
    // Oldest first, so the size cap evicts the folders written longest ago.
    for folder in folders {
        let is_expired = expired_before.is_some_and(|before| folder.last_written < before);
        let is_recent = recent_since.is_none_or(|since| folder.last_written >= since);
        let is_over_cap = bytes_kept > MAX_TOTAL_BYTES && !is_recent;
        if !is_expired && !is_over_cap {
            continue;
        }
        match std::fs::remove_dir_all(&folder.path) {
            Ok(()) => {
                bytes_kept = bytes_kept.saturating_sub(folder.bytes);
                log_removed(&folder.path);
            }
            // Another process that writes the same dump folder removed it first.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                bytes_kept = bytes_kept.saturating_sub(folder.bytes);
            }
            Err(error) => log_not_removed(&folder.path, error.kind()),
        }
    }
}

/// The folder's bytes and newest modified time, its own and every file's under it. A dump
/// appends to an existing file, which leaves the folder's own time alone. `None` when a time
/// cannot be read.
fn measure(path: PathBuf) -> Option<DumpFolder> {
    let (bytes, last_written) = walk(&path)?;
    Some(DumpFolder {
        path,
        bytes,
        last_written,
    })
}

fn walk(folder: &Path) -> Option<(u64, SystemTime)> {
    let mut last_written = std::fs::metadata(folder).ok()?.modified().ok()?;
    let mut bytes: u64 = 0;
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let metadata = entry.metadata().ok()?;
        if metadata.is_dir() {
            let (inner_bytes, inner_written) = walk(&entry.path())?;
            bytes = bytes.saturating_add(inner_bytes);
            last_written = last_written.max(inner_written);
        } else {
            bytes = bytes.saturating_add(metadata.len());
            last_written = last_written.max(metadata.modified().ok()?);
        }
    }
    Some((bytes, last_written))
}

fn log_removed(folder: &Path) {
    tracing::info!(
        file.directory = %redacted_path(folder),
        "removed a dump folder past its retention"
    );
}

fn log_not_removed(folder: &Path, kind: std::io::ErrorKind) {
    tracing::warn!(
        file.directory = %redacted_path(folder),
        error.kind = ?kind,
        "could not remove a dump folder past its retention"
    );
}
