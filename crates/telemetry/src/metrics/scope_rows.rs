//! How a scope's rows reach their file: the sampler's grid, the row's line, and the target's cap.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Map, Value};

use super::budget::{DayBudget, FolderBudget, day_has_room, folder_has_room};
use super::points::Instrument;
use super::{DAILY_FILE_PREFIX, METRICS_FILE_NAME};
use crate::env::{append_daily, daily_path, utc_date};
use crate::line::encode;
use crate::private_file::{create_folder, open_append, redacted_path};
use crate::trace::TraceId;

pub(super) struct ScopeShared {
    target: RowTarget,
    pub(super) instruments: Mutex<Vec<Instrument>>,
    is_write_failure_logged: AtomicBool,
}

pub(super) enum RowTarget {
    /// `metrics.jsonl` in a call's dump folder, under the folder's size cap.
    CallFolder {
        folder: PathBuf,
        trace_id: TraceId,
        budget: Arc<Mutex<FolderBudget>>,
        /// Held open between rows: a call writes one a second, and an open per row costs a
        /// `mkdir` check, a `symlink_metadata` and an `open`.
        file: Mutex<HeldRowFile>,
    },
    /// `metrics-<UTC date>.jsonl` in the log folder, under the day's size cap.
    Daily {
        log_dir: PathBuf,
        budget: Mutex<DayBudget>,
    },
}

/// A call folder's `metrics.jsonl` as one scope holds it. A failed write closes it, so the next
/// row opens the file afresh.
pub(super) enum HeldRowFile {
    Closed,
    Open(File),
}

impl HeldRowFile {
    fn append(&mut self, folder: &Path, path: &Path, line: &[u8]) -> std::io::Result<()> {
        if let Self::Closed = self {
            create_folder(folder)?;
            *self = Self::Open(open_append(path)?);
        }
        let written = match self {
            Self::Open(file) => file.write_all(line),
            Self::Closed => Ok(()),
        };
        if written.is_err() {
            *self = Self::Closed;
        }
        written
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum RowRecord {
    Metric,
}

#[derive(Serialize)]
struct RowLine<'a> {
    record: RowRecord,
    timestamp: Timestamp,
    #[serde(rename = "service.name", skip_serializing_if = "Option::is_none")]
    service_name: Option<&'a str>,
    #[serde(
        rename = "service.instance.id",
        skip_serializing_if = "Option::is_none"
    )]
    instance_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace_id: Option<TraceId>,
    interval_ms: u32,
    points: &'a Map<String, Value>,
}

// Rows land on a fixed grid from the scope's start, so a slow write does not shift later rows.
pub(super) fn run_sampler(shared: &ScopeShared, stopped: &mpsc::Receiver<()>, interval_ms: u32) {
    let interval = Duration::from_millis(u64::from(interval_ms.max(1)));
    let mut next_row_at = Instant::now() + interval;
    loop {
        let wait = next_row_at.saturating_duration_since(Instant::now());
        match stopped.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {
                shared.write_sampled(interval_ms);
                next_row_at += interval;
                let now = Instant::now();
                // A Mac that slept skips the rows it missed instead of writing them all at once.
                while next_row_at <= now {
                    next_row_at += interval;
                }
            }
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                shared.write_sampled(interval_ms);
                return;
            }
        }
    }
}

impl ScopeShared {
    pub(super) fn new(target: RowTarget) -> Self {
        Self {
            target,
            instruments: Mutex::new(Vec::new()),
            is_write_failure_logged: AtomicBool::new(false),
        }
    }

    fn write_sampled(&self, interval_ms: u32) {
        let at = Timestamp::now();
        let mut points = Map::new();
        {
            let mut instruments = self
                .instruments
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            instruments.retain(|instrument| {
                if let Some(point) = instrument.point() {
                    points.insert(instrument.key.clone(), point);
                }
                !instrument.is_dropped()
            });
        }
        if points.is_empty() {
            return;
        }
        self.write_own(at, interval_ms, &points);
    }

    /// A row of this process's points, with its resource's service fields.
    pub(super) fn write_own(&self, at: Timestamp, interval_ms: u32, points: &Map<String, Value>) {
        let resource = crate::init::installed_resource();
        self.write(
            at,
            interval_ms,
            resource.as_ref().map(|resource| resource.service_name),
            resource
                .as_ref()
                .map(|resource| resource.instance_id.as_str()),
            points,
        );
    }

    pub(super) fn write(
        &self,
        at: Timestamp,
        interval_ms: u32,
        service_name: Option<&str>,
        instance_id: Option<&str>,
        points: &Map<String, Value>,
    ) {
        let trace_id = match &self.target {
            RowTarget::CallFolder { trace_id, .. } => Some(*trace_id),
            RowTarget::Daily { .. } => None,
        };
        let row = RowLine {
            record: RowRecord::Metric,
            timestamp: at,
            service_name,
            instance_id,
            trace_id,
            interval_ms,
            points,
        };
        let Some(line) = encode(&row) else {
            return;
        };
        let line_bytes = u64::try_from(line.len()).unwrap_or(u64::MAX);
        let (path, written) = match &self.target {
            RowTarget::CallFolder {
                folder,
                budget,
                file,
                ..
            } => {
                let path = folder.join(METRICS_FILE_NAME);
                if !folder_has_room(budget, folder, line_bytes) {
                    return;
                }
                let written = file
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .append(folder, &path, &line);
                (path, written)
            }
            RowTarget::Daily { log_dir, budget } => {
                let path = daily_path(log_dir, DAILY_FILE_PREFIX, at);
                if !day_has_room(budget, &path, utc_date(at), line_bytes) {
                    return;
                }
                let written = append_daily(log_dir, DAILY_FILE_PREFIX, at, &line);
                (path, written)
            }
        };
        // Once per scope: a full disk would otherwise log every second.
        if let Err(error) = written
            && !self.is_write_failure_logged.swap(true, Ordering::Relaxed)
        {
            tracing::warn!(
                file.path = %redacted_path(&path),
                exception.message = %error,
                "could not write a metrics row"
            );
        }
    }
}
