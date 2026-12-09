//! `lifefs debug timeline`: the daily log lines of chosen services in a time window, merged on
//! one clock. Stored times stay UTC; the caller words each printed time, in the server zone for
//! the CLI (decision 127).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Write};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::field_policy::value_text;
use crate::log_file::{dated_log_files, utc_date};
use crate::parsed::{Entry, Line, LogEntry, parse_line};
use crate::private_file::redacted_path;
use crate::resource::Service;

/// The attributes a printed log line names after its body.
const NOTED_KEYS: [&str; 3] = ["event.name", "error.kind", "code.filepath"];

/// Which lines a timeline keeps.
#[derive(Debug, Clone)]
pub struct TimelineQuery {
    pub services: Vec<Service>,
    /// UTC, inclusive.
    pub since: Timestamp,
    /// UTC, inclusive.
    pub until: Timestamp,
    /// 32 hex digits. `Some` keeps the trace's log and span lines only.
    pub trace_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum TimelineError {
    #[error("could not read the log folder or file {path}: {source}")]
    Read {
        /// With the home folder as `~`.
        path: String,
        source: std::io::Error,
    },
}

/// Lines from the log files, oldest first.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub lines: Vec<Line>,
    /// Lines that were not in the telemetry format, such as a line cut by a crash.
    pub skipped_line_count: usize,
    /// Each process's resource attributes, by `service.instance.id`.
    resources: HashMap<String, Map<String, Value>>,
}

impl Timeline {
    /// Reads the daily files of `query.services` in `log_dir` whose UTC day overlaps the window.
    ///
    /// # Errors
    ///
    /// [`TimelineError::Read`] when the folder or a file cannot be read.
    pub fn read_log_dir(log_dir: &Path, query: &TimelineQuery) -> Result<Self, TimelineError> {
        let (first_day, last_day) = (utc_date(query.since), utc_date(query.until));
        let mut timeline = Self::default();
        for service in &query.services {
            let files =
                dated_log_files(log_dir, *service).map_err(|source| read_error(log_dir, source))?;
            for (day, path) in files {
                if day >= first_day && day <= last_day {
                    timeline.read_file(&path, query)?;
                }
            }
        }
        timeline.lines.sort_by_key(|line| line.at);
        Ok(timeline)
    }

    fn read_file(&mut self, path: &Path, query: &TimelineQuery) -> Result<(), TimelineError> {
        let file = std::fs::File::open(path).map_err(|source| read_error(path, source))?;
        for text in BufReader::new(file).split(b'\n') {
            let text = text.map_err(|source| read_error(path, source))?;
            if text.is_empty() {
                continue;
            }
            let Ok(line) = parse_line(&text) else {
                self.skipped_line_count += 1;
                continue;
            };
            if let (Entry::Resource(resource), Some(instance_id)) = (&line.entry, &line.instance_id)
            {
                self.resources.insert(instance_id.clone(), resource.clone());
            }
            if is_kept(&line, query) {
                self.lines.push(line);
            }
        }
        Ok(())
    }

    /// One row per line: the time as `shown_at` words it, service, severity and what happened.
    /// The time zone and its label belong to the caller, so this crate holds no zone rule.
    ///
    /// # Errors
    ///
    /// Returns the error from writing to `out`.
    pub fn write(
        &self,
        shown_at: impl Fn(Timestamp) -> String,
        mut out: impl Write,
    ) -> std::io::Result<()> {
        for line in &self.lines {
            let severity = match &line.entry {
                Entry::Log(log) => log.severity.text(),
                Entry::Resource(_)
                | Entry::Dump { .. }
                | Entry::Span(_)
                | Entry::Metric(_)
                | Entry::Env(_) => "",
            };
            let trace = line
                .trace_id()
                .and_then(|trace_id| trace_id.get(..8))
                .map_or_else(String::new, |short| format!("  trace {short}"));
            writeln!(
                out,
                "{}  {:<7}  {severity:<5}  {}{trace}",
                shown_at(line.at),
                line.service,
                self.describe(line),
            )?;
        }
        if self.skipped_line_count > 0 {
            writeln!(
                out,
                "skipped {} lines not in the telemetry format",
                self.skipped_line_count
            )?;
        }
        Ok(())
    }

    fn describe(&self, line: &Line) -> String {
        match &line.entry {
            Entry::Resource(_) => {
                let resource = line
                    .instance_id
                    .as_ref()
                    .and_then(|instance_id| self.resources.get(instance_id));
                let field = |key: &str| {
                    resource
                        .and_then(|resource| resource.get(key))
                        .map_or_else(|| "?".to_owned(), shown)
                };
                format!(
                    "process started: version {}, pid {}",
                    field("service.version"),
                    field("process.pid")
                )
            }
            Entry::Dump { reason, .. } => {
                format!("recorder dump: {}", reason.as_deref().unwrap_or("?"))
            }
            Entry::Log(log) => describe_log(log),
            Entry::Metric(row) => format!("metric row: {} points", row.points.len()),
            Entry::Env(_) => "environment row".to_owned(),
            Entry::Span(span) => {
                let length = line.at.duration_since(span.started_at);
                format!(
                    "span {} ended after {:.3} s",
                    span.name,
                    length.as_secs_f64()
                )
            }
        }
    }
}

fn is_kept(line: &Line, query: &TimelineQuery) -> bool {
    let is_in_window = line.at >= query.since && line.at <= query.until;
    let is_in_trace = query
        .trace_id
        .as_deref()
        .is_none_or(|wanted| line.trace_id() == Some(wanted));
    is_in_window && is_in_trace
}

fn describe_log(log: &LogEntry) -> String {
    let mut text = log.body.clone();
    let notes: Vec<String> = NOTED_KEYS
        .into_iter()
        .filter_map(|key| {
            let value = log.attributes.get(key)?;
            // The body often is the event name already.
            (value.as_str() != Some(log.body.as_str())).then(|| format!("{key}={}", shown(value)))
        })
        .collect();
    if !notes.is_empty() {
        let _infallible = write!(text, " ({})", notes.join(", "));
    }
    text
}

fn shown(value: &Value) -> String {
    value_text(value.clone())
}

fn read_error(path: &Path, source: std::io::Error) -> TimelineError {
    TimelineError::Read {
        path: redacted_path(&PathBuf::from(path)),
        source,
    }
}
