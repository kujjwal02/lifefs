//! The JSON line shape every sink writes, and the layer that writes it.
//!
//! Four kinds of line, told apart by `record`:
//!
//! - `resource`: the process's resource, first in each log file the process opens.
//! - `dump`: the resource, the reason and the drop counts, first in each recorder dump.
//! - `log`: one event. Its attributes are the fields of every enclosing span, outer first, then
//!   the event's own, so a line inside a call's span carries `call.id`.
//! - `span`: one closed span inside a trace, with its start, parent and own fields.
//!
//! Every `log` and `span` line also carries `service.name` and `service.instance.id`, since two
//! processes of one service append to the same file. A line holds at most 16 KiB: a longer one
//! is replaced by a short line with its size.

use std::cell::Cell;
use std::sync::Arc;

use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Map, Value};
use tracing::span::Id;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

use crate::drop_count::{Dropped, count};
use crate::field_policy::{FieldCollector, Origin, cap_fields, truncated};
use crate::init::FileRule;
use crate::keys;
use crate::log_file::{DailyLogFile, FileSink};
use crate::recorder::FlightRecorder;
use crate::resource::Resource;
use crate::span_context::{SpanRecord, derived_trace_id};
use crate::tap::{LineTap, installed_tap};
use crate::trace::{SpanId, TraceId};

const MAX_LINE_BYTES: usize = 16 * 1024;
/// The body an over-cap line keeps.
const OVER_CAP_BODY_BYTES: usize = 256;

/// Takes finished lines, each ending in a newline.
pub(crate) trait LineSink: Send + Sync + 'static {
    fn take_line(&self, at: Timestamp, line: Vec<u8>);
}

impl<K: LineSink> LineSink for Arc<K> {
    fn take_line(&self, at: Timestamp, line: Vec<u8>) {
        K::take_line(self, at, line);
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecordKind {
    Resource,
    Dump,
    Log,
    Span,
}

#[derive(Serialize)]
pub(crate) struct ResourceLine<'a> {
    pub record: RecordKind,
    pub timestamp: Timestamp,
    pub resource: &'a Resource,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub attributes: Map<String, Value>,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct LogLine<'a> {
    pub record: RecordKind,
    pub timestamp: Timestamp,
    pub severity_text: &'static str,
    pub severity_number: u8,
    pub body: &'a str,
    #[serde(rename = "service.name")]
    pub service_name: &'a str,
    #[serde(rename = "service.instance.id")]
    pub instance_id: &'a str,
    /// The `tracing` target: the module that logged, as an instrumentation scope.
    pub scope: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<TraceId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_id: Option<SpanId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<SpanName<'a>>,
    pub attributes: &'a Map<String, Value>,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct SpanName<'a> {
    name: &'a str,
}

#[derive(Serialize)]
struct SpanLine<'a> {
    record: RecordKind,
    timestamp: Timestamp,
    #[serde(rename = "service.name")]
    service_name: &'a str,
    #[serde(rename = "service.instance.id")]
    instance_id: &'a str,
    scope: &'a str,
    trace_id: TraceId,
    span_id: SpanId,
    span: ClosedSpan<'a>,
    attributes: &'a Map<String, Value>,
}

#[derive(Serialize)]
struct ClosedSpan<'a> {
    name: &'a str,
    start_timestamp: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent_span_id: Option<SpanId>,
}

/// Encodes each event, and each closed span inside a trace, once, and hands the same bytes to
/// the recorder and, at the file's level, to the log file. One encoding means one timestamp: a
/// recorder dump then repeats the log file's lines byte for byte. `Text` fields go only into a
/// second encoding for the text file. The layer runs under the recorder's filter, which keeps
/// everything the file's does.
pub(crate) struct LineLayer {
    pub(crate) file: FileSink,
    pub(crate) file_rule: FileRule,
    pub(crate) recorder: Arc<FlightRecorder>,
    /// `None` when the process logs to stderr: its `Text` fields are dropped.
    pub(crate) text: Option<DailyLogFile>,
    pub(crate) resource: Arc<Resource>,
}

impl LineLayer {
    /// Hands the line to the sinks, and to `tap` when it wants the line.
    fn take_line(
        &self,
        metadata: &Metadata<'_>,
        at: Timestamp,
        line: Vec<u8>,
        tap: Option<&dyn LineTap>,
    ) {
        let _inside = SinkEntry::enter();
        // A line the tap logged would come back through this layer into the tap, which may hold
        // its own lock then. Inside the sink mark, a panic in the tap does not log either.
        if let Some(tap) = tap {
            tap.take(&line);
        }
        if self.file_rule.keeps(metadata) {
            self.file.take_line(at, line.clone());
        }
        self.recorder.take_line(at, line);
    }

    fn take_text_line(&self, at: Timestamp, line: &LogLine<'_>, text: Map<String, Value>) {
        let Some(text_file) = &self.text else {
            return;
        };
        let mut attributes = line.attributes.clone();
        attributes.extend(text);
        let with_text = LogLine {
            attributes: &attributes,
            ..*line
        };
        let _inside = SinkEntry::enter();
        text_file.take_line(at, encode_capped(&with_text));
    }
}

impl<S> tracing_subscriber::Layer<S> for LineLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let at = Timestamp::now();
        let metadata = event.metadata();
        let mut collector = FieldCollector::new(Origin::of(metadata));
        let enclosing = enclosing_spans(event, &context, &mut collector);
        let mut own_fields = FieldCollector::new(Origin::of(metadata));
        event.record(&mut own_fields);
        // The event's own `call.id` names its call even inside another call's span.
        let own_trace_id = derived_trace_id(&own_fields.attributes);
        collector.attributes.extend(own_fields.attributes);
        collector.text.extend(own_fields.text);
        collector.body = own_fields.body;
        collector.log_target = own_fields.log_target;
        cap_fields(&mut collector.attributes);
        let trace_id = own_trace_id
            .or_else(|| {
                enclosing
                    .iter()
                    .rev()
                    .find_map(|(_, trace_id, _)| *trace_id)
            })
            .or_else(|| derived_trace_id(&collector.attributes));
        // A span id outside the line's trace would point into another trace.
        let innermost = trace_id.and_then(|trace_id| {
            enclosing
                .iter()
                .rev()
                .find(|(_, span_trace_id, _)| *span_trace_id == Some(trace_id))
                .copied()
        });
        let level = *metadata.level();
        let line = LogLine {
            record: RecordKind::Log,
            timestamp: at,
            severity_text: level.as_str(),
            severity_number: severity_number(level),
            body: collector.body.as_deref().unwrap_or_default(),
            service_name: self.resource.service_name,
            instance_id: &self.resource.instance_id,
            scope: collector
                .log_target
                .as_deref()
                .unwrap_or_else(|| metadata.target()),
            trace_id,
            span_id: innermost.map(|(span_id, _, _)| span_id),
            span: innermost.map(|(_, _, name)| SpanName { name }),
            attributes: &collector.attributes,
        };
        let tap = installed_tap().filter(|tap| {
            matches!(
                collector.attributes.get(keys::EVENT_NAME),
                Some(Value::String(event_name)) if tap.wants_event(event_name)
            )
        });
        self.take_line(metadata, at, encode_capped(&line), tap);
        if !collector.text.is_empty() {
            self.take_text_line(at, &line, collector.text);
        }
    }

    fn on_close(&self, id: Id, context: Context<'_, S>) {
        let Some(span) = context.span(&id) else {
            return;
        };
        let extensions = span.extensions();
        let Some(record) = extensions.get::<SpanRecord>() else {
            return;
        };
        // Spans outside a call or a run would only repeat what their events say.
        let Some(trace_id) = record.trace_id else {
            return;
        };
        let at = Timestamp::now();
        let mut attributes = record.fields.clone();
        cap_fields(&mut attributes);
        let line = SpanLine {
            record: RecordKind::Span,
            timestamp: at,
            service_name: self.resource.service_name,
            instance_id: &self.resource.instance_id,
            scope: span.metadata().target(),
            trace_id,
            span_id: record.span_id,
            span: ClosedSpan {
                name: span.name(),
                start_timestamp: record.started_at,
                parent_span_id: record.parent_span_id,
            },
            attributes: &attributes,
        };
        let encoded = encode(&line).unwrap_or_default();
        let encoded = if encoded.len() > MAX_LINE_BYTES {
            count(Dropped::LineOverSizeCap);
            let short = SpanLine {
                attributes: &over_cap_attributes(encoded.len()),
                ..line
            };
            encode(&short).unwrap_or_default()
        } else {
            encoded
        };
        // Detectors read events, not closed spans.
        self.take_line(span.metadata(), at, encoded, None);
    }
}

/// (span id, trace id, name) of each span around the event, outer first. Their fields go into
/// `collector`, outer first, so an inner span's value wins.
fn enclosing_spans<S>(
    event: &Event<'_>,
    context: &Context<'_, S>,
    collector: &mut FieldCollector,
) -> Vec<(SpanId, Option<TraceId>, &'static str)>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    let mut enclosing = Vec::new();
    if let Some(scope) = context.event_scope(event) {
        for span in scope.from_root() {
            if let Some(record) = span.extensions().get::<SpanRecord>() {
                collector.attributes.extend(record.fields.clone());
                collector.text.extend(record.text.clone());
                enclosing.push((record.span_id, record.trace_id, span.name()));
            }
        }
    }
    enclosing
}

thread_local! {
    static IS_INSIDE_SINK: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is inside a sink, which may hold the log file's or the ring's lock. A
/// panic there must not dump the recorder: the dump would wait on the lock this thread holds.
pub(crate) fn is_inside_sink() -> bool {
    IS_INSIDE_SINK.with(Cell::get)
}

/// Marks the thread inside a sink until dropped. A sink logs too, as the old file removal does,
/// so the drop restores the mark it found.
struct SinkEntry {
    was_inside: bool,
}

impl SinkEntry {
    fn enter() -> Self {
        Self {
            was_inside: IS_INSIDE_SINK.with(|inside| inside.replace(true)),
        }
    }
}

impl Drop for SinkEntry {
    fn drop(&mut self) {
        IS_INSIDE_SINK.with(|inside| inside.set(self.was_inside));
    }
}

/// One line with its newline. `None` only for a value serde cannot write, which the fields
/// here never hold.
pub(crate) fn encode(line: &impl Serialize) -> Option<Vec<u8>> {
    let mut encoded = serde_json::to_vec(line).ok()?;
    encoded.push(b'\n');
    Some(encoded)
}

/// The log line encoded, or a short line in its place when it is over 16 KiB.
pub(crate) fn encode_capped(line: &LogLine<'_>) -> Vec<u8> {
    let encoded = encode(line).unwrap_or_default();
    if encoded.len() <= MAX_LINE_BYTES {
        return encoded;
    }
    count(Dropped::LineOverSizeCap);
    let body = truncated(line.body, OVER_CAP_BODY_BYTES);
    let attributes = over_cap_attributes(encoded.len());
    let short = LogLine {
        body: &body,
        attributes: &attributes,
        ..*line
    };
    encode(&short).unwrap_or_default()
}

fn over_cap_attributes(line_bytes: usize) -> Map<String, Value> {
    let mut attributes = Map::new();
    attributes.insert(
        keys::EVENT_NAME.to_owned(),
        Value::String(keys::LINE_OVER_CAP.to_owned()),
    );
    attributes.insert(keys::LINE_BYTES.to_owned(), Value::from(line_bytes));
    attributes
}

// OpenTelemetry's severity numbers: the first of each range.
pub(crate) fn severity_number(level: Level) -> u8 {
    if level == Level::ERROR {
        17
    } else if level == Level::WARN {
        13
    } else if level == Level::INFO {
        9
    } else if level == Level::DEBUG {
        5
    } else {
        1
    }
}
