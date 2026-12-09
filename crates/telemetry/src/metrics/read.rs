//! A `metric` row read back, for [`crate::parsed`].

use jiff::Timestamp;
use serde_json::{Map, Number, Value};

use crate::parsed::LineError;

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

impl MetricPoint {
    #[must_use]
    pub fn value_f64(&self) -> f64 {
        self.value.as_f64().unwrap_or_default()
    }

    /// The attribute's text: a string as is, any other value in JSON.
    #[must_use]
    pub fn attribute(&self, key: &str) -> Option<String> {
        self.attributes.get(key).map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => value.to_string(),
        })
    }
}

/// The row in a `metric` line's fields, which it takes `points` from.
///
/// # Errors
///
/// [`LineError::PointNotObject`] or [`LineError::PointWithoutValue`] for the first bad point.
pub(crate) fn metric_row(fields: &mut Map<String, Value>) -> Result<MetricRow, LineError> {
    let points = match fields.remove("points") {
        Some(Value::Object(points)) => points,
        _ => Map::new(),
    };
    let points = points
        .into_iter()
        .map(|(key, point)| metric_point(key, point))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MetricRow {
        trace_id: fields
            .get("trace_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        interval_ms: fields.get("interval_ms").and_then(Value::as_u64),
        points,
    })
}

/// One entry of a row's `points`. The key is the name, then `|` and the attributes when one name
/// has several series.
fn metric_point(key: String, point: Value) -> Result<MetricPoint, LineError> {
    let Value::Object(mut point) = point else {
        return Err(LineError::PointNotObject { key });
    };
    let Some(Value::Number(value)) = point.remove("value") else {
        return Err(LineError::PointWithoutValue { key });
    };
    let name = key.split_once('|').map_or(key.as_str(), |(name, _)| name);
    Ok(MetricPoint {
        name: name.to_owned(),
        value,
        unit: point
            .get("unit")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default(),
        start: point
            .get("start_timestamp")
            .and_then(Value::as_str)
            .and_then(|text| text.parse().ok()),
        attributes: match point.remove("attributes") {
            Some(Value::Object(attributes)) => attributes,
            _ => Map::new(),
        },
    })
}
