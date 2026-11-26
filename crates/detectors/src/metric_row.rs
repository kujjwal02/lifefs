//! A level row as meeting-capture's `telemetry::parsed` read it (9ea7e3a). lifefs's telemetry
//! crate writes and parses no metric rows, so no line yields one here.

use jiff::Timestamp;
use serde_json::{Map, Number, Value};
use telemetry::parsed::Line;

#[derive(Debug, Clone)]
pub struct MetricRow {
    /// Set on the rows of a call.
    pub trace_id: Option<String>,
    pub interval_ms: Option<u64>,
    pub points: Vec<MetricPoint>,
}

#[derive(Debug, Clone)]
pub struct MetricPoint {
    /// The OpenTelemetry metric name, without the attribute suffix of the row's key.
    pub name: String,
    pub value: Number,
    pub unit: String,
    pub attributes: Map<String, Value>,
    /// Set on a cumulative counter: when it started counting.
    pub start: Option<Timestamp>,
}

/// The line's level row. lifefs lines carry none.
pub(crate) fn metric_row(_line: &Line) -> Option<&MetricRow> {
    None
}
