//! The telemetry line format read back: one JSON line becomes a [`Line`].
//!
//! [`parse_line`] reads the format the `record` field marks.

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::keys;
pub use crate::metrics::read::{MetricPoint, MetricRow};

/// One telemetry line.
#[derive(Debug, Clone)]
pub struct Line {
    pub at: Timestamp,
    pub service: String,
    pub instance_id: Option<String>,
    pub entry: Entry,
}

impl Line {
    /// The trace of a log or span line, or of a call's metric row.
    #[must_use]
    pub fn trace_id(&self) -> Option<&str> {
        match &self.entry {
            Entry::Log(log) => log.trace_id.as_deref(),
            Entry::Span(span) => Some(&span.trace_id),
            Entry::Metric(row) => row.trace_id.as_deref(),
            Entry::Resource(_) | Entry::Dump { .. } | Entry::Env(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Entry {
    /// A process's resource line, with its resource attributes.
    Resource(Map<String, Value>),
    /// A flight recorder dump, with the dumping process's resource attributes.
    Dump {
        reason: Option<String>,
        resource: Map<String, Value>,
    },
    Log(LogEntry),
    Span(SpanEntry),
    Metric(MetricRow),
    /// An environment line's fields, without `record` and `timestamp`.
    Env(Map<String, Value>),
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub severity: Severity,
    pub body: String,
    pub scope: Option<String>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
    pub attributes: Map<String, Value>,
}

impl LogEntry {
    /// The `event.name` attribute, when it is a string.
    #[must_use]
    pub fn event_name(&self) -> Option<&str> {
        self.attributes.get("event.name")?.as_str()
    }
}

#[derive(Debug, Clone)]
pub struct SpanEntry {
    pub name: String,
    pub scope: Option<String>,
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub started_at: Timestamp,
    pub attributes: Map<String, Value>,
}

/// A log line's severity, as `tracing` names its levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

impl Severity {
    const ALL: [Self; 6] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
        Self::Fatal,
    ];

    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Fatal => "FATAL",
        }
    }

    /// OpenTelemetry's severity number: the first of each level's range.
    #[must_use]
    pub fn number(self) -> u8 {
        match self {
            Self::Trace => 1,
            Self::Debug => 5,
            Self::Info => 9,
            Self::Warn => 13,
            Self::Error => 17,
            Self::Fatal => 21,
        }
    }

    /// Reads a severity in any letter case from `field`.
    ///
    /// # Errors
    ///
    /// [`LineError::UnknownSeverity`] when `text` names no level.
    pub fn parse(field: &'static str, text: &str) -> Result<Self, LineError> {
        Self::ALL
            .into_iter()
            .find(|severity| severity.text().eq_ignore_ascii_case(text))
            .ok_or_else(|| LineError::UnknownSeverity {
                field,
                text: text.to_owned(),
                options: Self::ALL.map(Self::text).join(", "),
            })
    }
}

/// Why a line does not follow the telemetry line format.
#[derive(Debug, thiserror::Error)]
pub enum LineError {
    #[error("the line is not JSON")]
    NotJson(#[source] serde_json::Error),
    #[error("the line is {json_type}, not a JSON object")]
    NotObject { json_type: &'static str },
    #[error("field `record` is missing; valid options: {options}")]
    MissingRecord { options: String },
    #[error("field `record` is {json_type}, not a string")]
    RecordNotText { json_type: &'static str },
    #[error("field `record` is {text:?}; valid options: {options}")]
    UnknownRecord { text: String, options: String },
    #[error("field `{field}` is {text:?}; valid options: {options}")]
    UnknownSeverity {
        field: &'static str,
        text: String,
        options: String,
    },
    #[error("field `{field}` is missing or not a string")]
    MissingText { field: &'static str },
    #[error("field `{field}` is missing or not an object")]
    MissingObject { field: &'static str },
    #[error("field `{field}` is {text:?}, not an RFC 3339 time")]
    BadTime {
        field: &'static str,
        text: String,
        #[source]
        source: jiff::Error,
    },
    #[error("metric point `{key}` is not an object")]
    PointNotObject { key: String },
    #[error("metric point `{key}`: field `value` is missing or not a number")]
    PointWithoutValue { key: String },
}

/// The kind of a telemetry line, from its `record` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordKind {
    Resource,
    Dump,
    Log,
    Span,
    Metric,
    Env,
}

impl RecordKind {
    const ALL: [Self; 6] = [
        Self::Resource,
        Self::Dump,
        Self::Log,
        Self::Span,
        Self::Metric,
        Self::Env,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Resource => "resource",
            Self::Dump => "dump",
            Self::Log => "log",
            Self::Span => "span",
            Self::Metric => "metric",
            Self::Env => "env",
        }
    }

    fn options() -> String {
        Self::ALL.map(Self::name).join(", ")
    }

    /// The kind a `record` field names. A value that is not a string is named by its JSON type.
    fn parse(record: &Value) -> Result<Self, LineError> {
        let Value::String(text) = record else {
            return Err(LineError::RecordNotText {
                json_type: json_type(record),
            });
        };
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == text)
            .ok_or_else(|| LineError::UnknownRecord {
                text: text.clone(),
                options: Self::options(),
            })
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Parses one line in the telemetry format.
///
/// # Errors
///
/// A [`LineError`] that names the field the line gets wrong.
pub fn parse_line(text: &[u8]) -> Result<Line, LineError> {
    let value: Value = serde_json::from_slice(text).map_err(LineError::NotJson)?;
    let json_type = json_type(&value);
    let Value::Object(fields) = value else {
        return Err(LineError::NotObject { json_type });
    };
    parse_record(fields)
}

/// Parses the fields of one line in the telemetry format, for a reader that holds them already.
///
/// # Errors
///
/// A [`LineError`] that names the field the line gets wrong.
pub fn parse_record(mut fields: Map<String, Value>) -> Result<Line, LineError> {
    let kind = match fields.get("record") {
        Some(record) => RecordKind::parse(record)?,
        None => {
            return Err(LineError::MissingRecord {
                options: RecordKind::options(),
            });
        }
    };
    let at = required_time(&fields, "timestamp")?;
    let (service, instance_id, entry) = match kind {
        RecordKind::Resource | RecordKind::Dump => resource_entry(kind, &mut fields)?,
        RecordKind::Log => {
            let entry = Entry::Log(log_entry(&mut fields)?);
            (
                required_text(&fields, "service.name")?,
                optional_text(&fields, "service.instance.id"),
                entry,
            )
        }
        RecordKind::Span => {
            let entry = Entry::Span(span_entry(&mut fields)?);
            (
                required_text(&fields, "service.name")?,
                optional_text(&fields, "service.instance.id"),
                entry,
            )
        }
        RecordKind::Metric => {
            let entry = Entry::Metric(crate::metrics::read::metric_row(&mut fields)?);
            (
                required_text(&fields, "service.name")?,
                optional_text(&fields, "service.instance.id"),
                entry,
            )
        }
        RecordKind::Env => {
            fields.remove("record");
            fields.remove("timestamp");
            (
                required_text(&fields, "service.name")?,
                optional_text(&fields, "service.instance.id"),
                Entry::Env(fields),
            )
        }
    };
    Ok(Line {
        at,
        service,
        instance_id,
        entry,
    })
}

type ParsedOrigin = (String, Option<String>, Entry);

// A `resource` or `dump` line: its service and instance come from the resource object.
fn resource_entry(
    kind: RecordKind,
    fields: &mut Map<String, Value>,
) -> Result<ParsedOrigin, LineError> {
    let Some(Value::Object(resource)) = fields.remove("resource") else {
        return Err(LineError::MissingObject { field: "resource" });
    };
    let service = required_text(&resource, "service.name")?;
    let instance_id = optional_text(&resource, "service.instance.id");
    let entry = match kind {
        RecordKind::Dump => Entry::Dump {
            reason: fields
                .get("attributes")
                .and_then(|attributes| attributes.get(keys::RECORDER_REASON)?.as_str())
                .map(str::to_owned),
            resource,
        },
        RecordKind::Resource
        | RecordKind::Log
        | RecordKind::Span
        | RecordKind::Metric
        | RecordKind::Env => Entry::Resource(resource),
    };
    Ok((service, instance_id, entry))
}

fn log_entry(fields: &mut Map<String, Value>) -> Result<LogEntry, LineError> {
    Ok(LogEntry {
        severity: Severity::parse("severity_text", &required_text(fields, "severity_text")?)?,
        body: optional_text(fields, "body").unwrap_or_default(),
        scope: optional_text(fields, "scope"),
        trace_id: optional_text(fields, "trace_id"),
        span_id: optional_text(fields, "span_id"),
        attributes: take_object(fields, "attributes"),
    })
}

fn span_entry(fields: &mut Map<String, Value>) -> Result<SpanEntry, LineError> {
    let Some(Value::Object(span)) = fields.get("span") else {
        return Err(LineError::MissingObject { field: "span" });
    };
    let (name, parent_span_id, started_at) = (
        required_text(span, "name")?,
        optional_text(span, "parent_span_id"),
        required_time(span, "start_timestamp")?,
    );
    Ok(SpanEntry {
        name,
        scope: optional_text(fields, "scope"),
        trace_id: required_text(fields, "trace_id")?,
        span_id: required_text(fields, "span_id")?,
        parent_span_id,
        started_at,
        attributes: take_object(fields, "attributes"),
    })
}

fn take_object(fields: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
    match fields.remove(key) {
        Some(Value::Object(object)) => object,
        _ => Map::new(),
    }
}

fn optional_text(fields: &Map<String, Value>, key: &str) -> Option<String> {
    fields.get(key)?.as_str().map(str::to_owned)
}

fn required_text(fields: &Map<String, Value>, field: &'static str) -> Result<String, LineError> {
    optional_text(fields, field).ok_or(LineError::MissingText { field })
}

fn required_time(fields: &Map<String, Value>, field: &'static str) -> Result<Timestamp, LineError> {
    let text = required_text(fields, field)?;
    text.parse().map_err(|source| LineError::BadTime {
        field,
        text,
        source,
    })
}
