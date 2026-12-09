//! The log file sink: one file per service per UTC day, `<service>-<YYYY-MM-DD>.jsonl`, 0600.
//!
//! Several processes of one service append to the same file, such as two CLI runs. Each line
//! goes out in one `write` on a file opened for append, so lines from two processes never
//! interleave. A service keeps 14 days of files and at most 1 GB: opening a day's file deletes
//! older files until both hold. A line that would pass 1 GB on the current day is dropped and
//! counted.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};

use crate::drop_count::{Dropped, count};
use crate::line::{LineSink, RecordKind, ResourceLine, encode};
use crate::private_file::{create_folder, open_append, redacted_path};
use crate::resource::{Resource, Service};

/// Daily files kept, today's included.
const RETENTION_DAYS: i32 = 14;
/// All of one service's daily files in one folder together.
const MAX_SERVICE_BYTES: u64 = 1024 * 1024 * 1024;
const EXTENSION: &str = ".jsonl";

/// Where the file layer writes.
pub(crate) enum FileSink {
    Daily(DailyLogFile),
    /// For a process run by hand with no log folder.
    Stderr,
}

impl LineSink for FileSink {
    fn take_line(&self, at: Timestamp, line: Vec<u8>) {
        match self {
            Self::Daily(file) => file.append(at, &line),
            Self::Stderr => {
                // Nowhere is left to report a failed write to stderr.
                let _unreported = std::io::stderr().lock().write_all(&line);
            }
        }
    }
}

impl LineSink for DailyLogFile {
    fn take_line(&self, at: Timestamp, line: Vec<u8>) {
        self.append(at, &line);
    }
}

pub(crate) struct DailyLogFile {
    dir: PathBuf,
    service: Service,
    resource: Arc<Resource>,
    open_day: Mutex<Option<OpenDay>>,
}

struct OpenDay {
    date: Date,
    file: File,
    /// What the day may still write before the service's files reach their cap.
    bytes_left: u64,
}

/// What opening a day's file deleted. It is logged after the file's lock is released, since the
/// lines come back to the same file.
#[must_use]
pub(crate) struct Pruned {
    removed: Vec<PathBuf>,
    failed: Vec<(PathBuf, std::io::ErrorKind)>,
}

impl Pruned {
    pub(crate) fn log(self) {
        for path in self.removed {
            log_removed(&path);
        }
        for (path, kind) in self.failed {
            log_not_removed(&path, kind);
        }
    }
}

fn log_removed(path: &Path) {
    tracing::info!(file.path = %redacted_path(path), "removed an old log file");
}

fn log_not_removed(path: &Path, kind: std::io::ErrorKind) {
    tracing::warn!(
        file.path = %redacted_path(path),
        error.kind = ?kind,
        "could not remove an old log file"
    );
}

impl DailyLogFile {
    /// Opens today's file now, so a folder the process cannot write fails at start, where the
    /// caller can still say so. Log the returned [`Pruned`] once the subscriber runs.
    pub(crate) fn open(
        dir: PathBuf,
        service: Service,
        resource: Arc<Resource>,
    ) -> std::io::Result<(Self, Pruned)> {
        create_folder(&dir)?;
        let log_file = Self {
            dir,
            service,
            resource,
            open_day: Mutex::new(None),
        };
        let now = Timestamp::now();
        let (opened, pruned) = log_file.open_day(utc_date(now), now)?;
        *log_file
            .open_day
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(opened);
        Ok((log_file, pruned))
    }

    fn append(&self, at: Timestamp, line: &[u8]) {
        let date = utc_date(at);
        let mut open_day = self.open_day.lock().unwrap_or_else(PoisonError::into_inner);
        // A line stamped just before midnight can reach the lock after the next day's file
        // opened. It goes into that file, so the files never flip back and forth.
        let is_new_day = open_day.as_ref().is_none_or(|open| date > open.date);
        let mut pruned = None;
        if is_new_day {
            match self.open_day(date, at) {
                Ok((opened, removed)) => {
                    *open_day = Some(opened);
                    pruned = Some(removed);
                }
                Err(error) => {
                    // The log is the place errors go, so stderr is all that is left. Unlike
                    // `eprintln!`, a failed write to stderr does not panic under this lock.
                    let _unreported = writeln!(
                        std::io::stderr(),
                        "could not open the log file in {}: {error}",
                        redacted_path(&self.dir)
                    );
                    *open_day = None;
                    return;
                }
            }
        }
        if let Some(open) = open_day.as_mut() {
            open.write(line);
        }
        drop(open_day);
        if let Some(pruned) = pruned {
            pruned.log();
        }
    }

    // Deletes what the retention and the cap allow, then opens the day's file with the resource
    // line first.
    fn open_day(&self, date: Date, at: Timestamp) -> std::io::Result<(OpenDay, Pruned)> {
        let (pruned, bytes_kept) = prune(&self.dir, self.service, date);
        let path = self.dir.join(file_name(self.service, date));
        let file = open_append(&path)?;
        let mut opened = OpenDay {
            date,
            file,
            bytes_left: MAX_SERVICE_BYTES.saturating_sub(bytes_kept),
        };
        let header = ResourceLine {
            record: RecordKind::Resource,
            timestamp: at,
            resource: &self.resource,
            attributes: serde_json::Map::new(),
        };
        if let Some(encoded) = encode(&header) {
            opened.write(&encoded);
        }
        Ok((opened, pruned))
    }
}

impl OpenDay {
    fn write(&mut self, line: &[u8]) {
        let length = u64::try_from(line.len()).unwrap_or(u64::MAX);
        if length > self.bytes_left {
            count(Dropped::LineOverDiskCap);
            return;
        }
        match self.file.write_all(line) {
            Ok(()) => self.bytes_left -= length,
            Err(error) => {
                let _unreported =
                    writeln!(std::io::stderr(), "could not write the log file: {error}");
            }
        }
    }
}

/// The service's daily log files with their dates, oldest first.
pub(crate) fn dated_log_files(
    dir: &Path,
    service: Service,
) -> std::io::Result<Vec<(Date, PathBuf)>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut dated: Vec<(Date, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let date = file_date(&entry.file_name().to_string_lossy(), service)?;
            Some((date, entry.path()))
        })
        .collect();
    dated.sort();
    Ok(dated)
}

/// The service's newest daily log file: today's, once the service has logged today. `None` when
/// the folder holds none of its files.
///
/// # Errors
///
/// The I/O error when the folder exists but cannot be listed.
pub fn newest_log_file(dir: &Path, service: Service) -> std::io::Result<Option<PathBuf>> {
    Ok(dated_log_files(dir, service)?.pop().map(|(_, path)| path))
}

// Deletes files older than the retention, then the oldest files before `today` while the
// service's files hold more than the cap. Returns what it did and the bytes still held.
fn prune(dir: &Path, service: Service, today: Date) -> (Pruned, u64) {
    let mut pruned = Pruned {
        removed: Vec::new(),
        failed: Vec::new(),
    };
    let Ok(files) = dated_log_files(dir, service) else {
        return (pruned, 0);
    };
    let cutoff = today.checked_sub((RETENTION_DAYS - 1).days()).ok();
    let sized: Vec<(Date, PathBuf, u64)> = files
        .into_iter()
        .map(|(date, path)| {
            let bytes = std::fs::metadata(&path).map_or(0, |metadata| metadata.len());
            (date, path, bytes)
        })
        .collect();
    let mut bytes_kept: u64 = sized.iter().map(|(_, _, bytes)| bytes).sum();
    for (date, path, bytes) in sized {
        let is_expired = cutoff.is_some_and(|cutoff| date < cutoff);
        let is_over_cap = bytes_kept > MAX_SERVICE_BYTES && date < today;
        if !is_expired && !is_over_cap {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {
                bytes_kept = bytes_kept.saturating_sub(bytes);
                pruned.removed.push(path);
            }
            // Another process of the service removed it first.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                bytes_kept = bytes_kept.saturating_sub(bytes);
            }
            Err(error) => pruned.failed.push((path, error.kind())),
        }
    }
    (pruned, bytes_kept)
}

/// The service's file for the UTC day of `at`. The panic hook writes there through its own
/// handle, so it never waits on a sink's lock.
pub(crate) fn daily_file_path(dir: &Path, service: Service, at: Timestamp) -> PathBuf {
    dir.join(file_name(service, utc_date(at)))
}

fn file_name(service: Service, date: Date) -> String {
    format!("{}-{date}{EXTENSION}", service.name())
}

// The date in a file name of this service. The rest of the name must be a date and nothing else,
// so one service never claims another's files.
pub(crate) fn file_date(file_name: &str, service: Service) -> Option<Date> {
    let date = file_name
        .strip_prefix(service.name())?
        .strip_prefix('-')?
        .strip_suffix(EXTENSION)?;
    date.parse().ok()
}

pub(crate) fn utc_date(at: Timestamp) -> Date {
    at.to_zoned(TimeZone::UTC).date()
}
