//! Metric rows: gauges and counters with OpenTelemetry names and UCUM units, one row per interval
//! while a scope is open.
//!
//! A [`MetricsScope`] owns a sampler thread. Each interval it writes one `metric` row with every
//! gauge set since the last row and every counter. A gauge nobody set in the interval is left out,
//! so a stalled source shows as a hole, not as its last value repeated. Counters are cumulative
//! from their creation, which `start_timestamp` gives.
//!
//! A row's `points` key is the metric name, or `name|k=v,k=v` with the attributes sorted when
//! the point has any. Each row is one `write` on a 0600 file opened for append, so several scopes
//! on one file never interleave their rows.
//!
//! A source that brings its own timing writes [`RowPoints`] through [`MetricsScope::write_row`]
//! instead: the audio helper's heartbeat levels, and the Meet extension's caption channel counts.
//! A scope from [`MetricsScope::open_rows`] has no sampler and takes only such rows.
//!
//! Targets:
//!
//! - A call's dump folder, `<dumps>/<call log id>/metrics.jsonl`. Every row carries the call's
//!   trace id. The folder stops taking rows at 50 MB, shared by every scope on it.
//! - The day's file, `<log folder>/metrics-<UTC date>.jsonl`, kept 14 days, written through
//!   [`DailyMetrics`]. It stops taking rows at 50 MB until the next UTC day.
//!
//! Points hold measures, counts and codes only, never content.

mod budget;
mod gauge_set;
mod points;
pub mod read;
mod scope_rows;

use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use jiff::Timestamp;
use serde_json::Value;

use budget::{DayBudget, folder_budget};
pub use gauge_set::{GaugeAttributes, GaugeSample, GaugeSet};
pub use points::RowPoints;
use points::{CounterCell, GaugeCell, Instrument, InstrumentKind, point_key};
use scope_rows::{HeldRowFile, RowTarget, ScopeShared, run_sampler};

use crate::trace::TraceId;

/// The file name in a call's dump folder.
const METRICS_FILE_NAME: &str = "metrics.jsonl";
/// Starts the name of the daily files in the log folder, `metrics-<UTC date>.jsonl`.
const DAILY_FILE_PREFIX: &str = "metrics";
/// The Meet extension, the one source that brings rows from outside a Rust process. It has no
/// `Service`: the native host writes its rows.
const MEET_EXTENSION_SERVICE_NAME: &str = "meet-extension";

/// One open scope on a call's dump folder. Dropping it writes a last row and stops the sampler.
pub struct MetricsScope {
    shared: Arc<ScopeShared>,
    /// The interval each row of this scope covers.
    interval_ms: u32,
    sampler: Sampler,
}

/// The day's file, `metrics-<UTC date>.jsonl`, with no sampler: its one writer brings each row and
/// the interval that row covers, so the interval can follow whether a call records.
pub struct DailyMetrics {
    shared: ScopeShared,
}

enum Sampler {
    /// A rows-only scope.
    None,
    Running {
        stop: mpsc::Sender<()>,
        thread: JoinHandle<()>,
    },
}

/// A value read at each row. Clones share the value.
#[derive(Clone)]
pub struct Gauge(Arc<GaugeCell>);

/// A cumulative count. Clones share the count.
#[derive(Clone)]
pub struct Counter(Arc<CounterCell>);

impl MetricsScope {
    /// A scope writing `metrics.jsonl` in the call's dump `folder`, one row every `interval_ms`,
    /// each row on the call's trace.
    #[must_use]
    pub fn open_call(folder: &Path, call_log_id: &str, interval_ms: u32) -> Self {
        Self::start(Self::call_target(folder, call_log_id), interval_ms)
    }

    /// A scope on the call's `metrics.jsonl` with no sampler: it writes only the rows given to
    /// [`MetricsScope::write_row`] and [`MetricsScope::write_meet_extension_row`]. `interval_ms`
    /// is the interval those rows cover.
    #[must_use]
    pub fn open_rows(folder: &Path, call_log_id: &str, interval_ms: u32) -> Self {
        Self {
            shared: Arc::new(ScopeShared::new(Self::call_target(folder, call_log_id))),
            interval_ms,
            sampler: Sampler::None,
        }
    }

    fn call_target(folder: &Path, call_log_id: &str) -> RowTarget {
        RowTarget::CallFolder {
            folder: folder.to_path_buf(),
            trace_id: TraceId::for_call(call_log_id),
            budget: folder_budget(folder),
            file: Mutex::new(HeldRowFile::Closed),
        }
    }

    fn start(target: RowTarget, interval_ms: u32) -> Self {
        let shared = Arc::new(ScopeShared::new(target));
        let (stop, stopped) = mpsc::channel();
        let sampler_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("metrics".to_owned())
            .spawn(move || run_sampler(&sampler_shared, &stopped, interval_ms));
        let sampler = match spawned {
            Ok(thread) => Sampler::Running { stop, thread },
            Err(error) => {
                tracing::warn!(exception.message = %error, "could not start the metrics sampler");
                Sampler::None
            }
        };
        Self {
            shared,
            interval_ms,
            sampler,
        }
    }

    /// A gauge in this scope's rows. `attributes` are names and values, such as
    /// `[("audio.stem", "mic")]`. Dropping every clone removes it after its last value.
    #[must_use]
    pub fn gauge(&self, name: &str, unit: &'static str, attributes: &[(&str, &str)]) -> Gauge {
        let cell = Arc::new(GaugeCell::new());
        self.register(
            name,
            unit,
            attributes,
            InstrumentKind::Gauge(Arc::clone(&cell)),
        );
        Gauge(cell)
    }

    /// A counter in this scope's rows, cumulative from now. Dropping every clone removes it
    /// after its last row.
    #[must_use]
    pub fn counter(
        &self,
        name: &'static str,
        unit: &'static str,
        attributes: &[(&str, &str)],
    ) -> Counter {
        let cell = Arc::new(CounterCell::new());
        self.register(
            name,
            unit,
            attributes,
            InstrumentKind::Counter {
                cell: Arc::clone(&cell),
                started_at: Timestamp::now(),
            },
        );
        Counter(cell)
    }

    /// Writes a row of this process's points at `at`, with this scope's trace and interval. A
    /// row with no points writes nothing.
    pub fn write_row(&self, at: Timestamp, points: &RowPoints) {
        if !points.is_empty() {
            self.shared.write_own(at, self.interval_ms, &points.0);
        }
    }

    /// Writes a row of the Meet extension's points, with `service.name` `meet-extension` and this
    /// scope's trace and interval. The row carries no `service.instance.id`: the extension has no
    /// run id the host knows.
    pub fn write_meet_extension_row(&self, at: Timestamp, points: &RowPoints) {
        if !points.is_empty() {
            self.shared.write(
                at,
                self.interval_ms,
                Some(MEET_EXTENSION_SERVICE_NAME),
                None,
                &points.0,
            );
        }
    }

    fn register(
        &self,
        name: &str,
        unit: &'static str,
        attributes: &[(&str, &str)],
        kind: InstrumentKind,
    ) {
        let mut sorted: Vec<(&str, &str)> = attributes.to_vec();
        sorted.sort_unstable();
        let key = point_key(
            name,
            sorted
                .iter()
                .map(|(attribute, value)| (*attribute, (*value).to_owned())),
        );
        let attributes = sorted
            .iter()
            .map(|(attribute, value)| ((*attribute).to_owned(), Value::from(*value)))
            .collect();
        self.shared
            .instruments
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Instrument {
                key,
                unit,
                attributes,
                kind,
            });
    }
}

impl DailyMetrics {
    /// The day's file in `log_dir`, for metrics outside any call.
    #[must_use]
    pub fn open(log_dir: &Path) -> Self {
        Self {
            shared: ScopeShared::new(RowTarget::Daily {
                log_dir: log_dir.to_path_buf(),
                budget: Mutex::new(DayBudget::default()),
            }),
        }
    }

    /// Writes a row of this process's points at `at`, covering `interval_ms`. A row with no
    /// points writes nothing.
    pub fn write_row(&self, at: Timestamp, interval_ms: u32, points: &RowPoints) {
        if !points.is_empty() {
            self.shared.write_own(at, interval_ms, &points.0);
        }
    }
}

impl Drop for MetricsScope {
    fn drop(&mut self) {
        let Sampler::Running { stop, thread } = std::mem::replace(&mut self.sampler, Sampler::None)
        else {
            return;
        };
        drop(stop);
        if thread.join().is_err() {
            tracing::warn!("the metrics sampler panicked");
        }
    }
}

impl Gauge {
    pub fn set(&self, value: f64) {
        self.0.set(value);
    }
}

impl Counter {
    pub fn add(&self, count: u64) {
        self.0.add(count);
    }
}
