//! Span context: each span's W3C ids, its trace and its fields, kept in the span's extensions
//! for the line layer to read.
//!
//! The trace rule: a span with `trace.id` joins that trace, which another process started. A
//! span or an event with `call.id` starts the call's trace. One with
//! `meeting.id` and `input.revision` together starts the pipeline run's trace. Any other span
//! joins its parent's trace, or has none.

use jiff::Timestamp;
use serde_json::{Map, Value};
use tracing::Subscriber;
use tracing::span::{Attributes, Id, Record};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

use crate::field_policy::{FieldCollector, Origin, value_text};
use crate::keys;
use crate::trace::{SpanId, SpanIds, TraceId};

/// What the layers keep per open span, in the span's extensions.
pub(crate) struct SpanRecord {
    pub(crate) span_id: SpanId,
    pub(crate) parent_span_id: Option<SpanId>,
    pub(crate) trace_id: Option<TraceId>,
    pub(crate) fields: Map<String, Value>,
    /// `Text` fields, which only the text file holds.
    pub(crate) text: Map<String, Value>,
    pub(crate) started_at: Timestamp,
}

/// Gives each span its W3C ids and keeps its fields. Runs before the line layer, which reads
/// what it keeps.
pub(crate) struct SpanContextLayer {
    span_ids: SpanIds,
}

impl SpanContextLayer {
    pub(crate) fn new(span_ids: SpanIds) -> Self {
        Self { span_ids }
    }
}

impl<S> tracing_subscriber::Layer<S> for SpanContextLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let Some(span) = context.span(id) else {
            return;
        };
        let mut span_fields = FieldCollector::new(Origin::of(span.metadata()));
        attributes.record(&mut span_fields);
        let parent = span.parent().and_then(|parent| {
            parent
                .extensions()
                .get::<SpanRecord>()
                .map(|record| (record.span_id, record.trace_id))
        });
        // A parent outside any trace is no parent in OpenTelemetry: this span starts its trace.
        let traced_parent = parent.and_then(|(span_id, trace_id)| Some((span_id, trace_id?)));
        let trace_id = traced_parent
            .map(|(_, trace_id)| trace_id)
            .or_else(|| derived_trace_id(&span_fields.attributes));
        span.extensions_mut().insert(SpanRecord {
            span_id: self.span_ids.next(),
            parent_span_id: traced_parent.map(|(span_id, _)| span_id),
            trace_id,
            fields: span_fields.attributes,
            text: span_fields.text,
            started_at: Timestamp::now(),
        });
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, context: Context<'_, S>) {
        let Some(span) = context.span(id) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        let Some(record) = extensions.get_mut::<SpanRecord>() else {
            return;
        };
        let mut recorded = FieldCollector::new(Origin::of(span.metadata()));
        values.record(&mut recorded);
        record.fields.extend(recorded.attributes);
        record.text.extend(recorded.text);
        if record.trace_id.is_none() {
            record.trace_id = derived_trace_id(&record.fields);
        }
    }
}

/// The trace a span or an event starts from its own fields: an inbound one from `trace.id`, a
/// call's from `call.id`, a pipeline run's from `meeting.id` and `input.revision` together.
pub(crate) fn derived_trace_id(attributes: &Map<String, Value>) -> Option<TraceId> {
    if let Some(inbound) = attributes
        .get(keys::TRACE_ID)
        .and_then(|trace_id| TraceId::from_hex(&id_text(trace_id)))
    {
        return Some(inbound);
    }
    if let Some(call_id) = attributes.get(keys::CALL_ID) {
        return Some(TraceId::for_call(&id_text(call_id)));
    }
    match (
        attributes.get(keys::MEETING_ID),
        attributes.get(keys::INPUT_REVISION),
    ) {
        (Some(meeting_id), Some(revision)) => Some(TraceId::for_pipeline_run(
            &id_text(meeting_id),
            &id_text(revision),
        )),
        (None, _) | (_, None) => None,
    }
}

// The id as the process logged it: a string as is, a number in decimal.
fn id_text(value: &Value) -> String {
    value_text(value.clone())
}
