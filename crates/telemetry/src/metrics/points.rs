//! The points of a row: keys, values and attributes, from a scope's instruments or from a source
//! that builds its own row.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use jiff::Timestamp;
use serde_json::{Map, Number, Value};

/// The points of one row a source builds itself, keyed and shaped as the sampler's points.
#[derive(Default)]
pub struct RowPoints(pub(super) Map<String, Value>);

impl RowPoints {
    /// A gauge point. A value that is not finite is left out: JSON has no infinity.
    pub fn gauge(&mut self, name: &str, unit: &str, attributes: &[(&str, Value)], value: f64) {
        let Some(number) = Number::from_f64(value) else {
            return;
        };
        self.insert(name, unit, attributes, Value::Number(number), None);
    }

    /// A cumulative counter point, counted from `started_at`.
    pub fn counter(
        &mut self,
        name: &str,
        unit: &str,
        attributes: &[(&str, Value)],
        total: u64,
        started_at: Timestamp,
    ) {
        self.insert(name, unit, attributes, Value::from(total), Some(started_at));
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn insert(
        &mut self,
        name: &str,
        unit: &str,
        attributes: &[(&str, Value)],
        value: Value,
        started_at: Option<Timestamp>,
    ) {
        let mut sorted: Vec<&(&str, Value)> = attributes.iter().collect();
        sorted.sort_unstable_by_key(|(attribute, _)| *attribute);
        let key = point_key(
            name,
            sorted
                .iter()
                .map(|(attribute, value)| (*attribute, attribute_text(value))),
        );
        let attributes: Map<String, Value> = sorted
            .iter()
            .map(|(attribute, value)| ((*attribute).to_owned(), value.clone()))
            .collect();
        self.0
            .insert(key, point(value, started_at, unit, attributes));
    }
}

/// One point's object: its value, a counter's start, its unit and its attributes.
fn point(
    value: Value,
    started_at: Option<Timestamp>,
    unit: &str,
    attributes: Map<String, Value>,
) -> Value {
    let mut point = Map::new();
    point.insert("value".to_owned(), value);
    if let Some(started_at) = started_at {
        point.insert(
            "start_timestamp".to_owned(),
            Value::String(started_at.to_string()),
        );
    }
    point.insert("unit".to_owned(), Value::from(unit));
    if !attributes.is_empty() {
        point.insert("attributes".to_owned(), Value::Object(attributes));
    }
    Value::Object(point)
}

/// An attribute value as a point key spells it: text as it is, a number or a flag as JSON.
fn attribute_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            value.to_string()
        }
    }
}

/// `name`, or `name|k=v,k=v` with the attributes in the order given.
pub(super) fn point_key<'a>(name: &str, sorted: impl Iterator<Item = (&'a str, String)>) -> String {
    let pairs: Vec<String> = sorted
        .map(|(attribute, value)| format!("{attribute}={value}"))
        .collect();
    if pairs.is_empty() {
        name.to_owned()
    } else {
        format!("{name}|{}", pairs.join(","))
    }
}

pub(super) struct GaugeCell {
    value_bits: AtomicU64,
    is_fresh: AtomicBool,
}

impl GaugeCell {
    pub(super) fn new() -> Self {
        Self {
            value_bits: AtomicU64::new(0),
            is_fresh: AtomicBool::new(false),
        }
    }

    pub(super) fn set(&self, value: f64) {
        self.value_bits.store(value.to_bits(), Ordering::Relaxed);
        self.is_fresh.store(true, Ordering::Release);
    }

    /// The value set since the last take, once.
    fn take(&self) -> Option<f64> {
        self.is_fresh
            .swap(false, Ordering::Acquire)
            .then(|| f64::from_bits(self.value_bits.load(Ordering::Relaxed)))
    }
}

pub(super) struct CounterCell {
    total: AtomicU64,
}

impl CounterCell {
    pub(super) fn new() -> Self {
        Self {
            total: AtomicU64::new(0),
        }
    }

    pub(super) fn add(&self, count: u64) {
        self.total.fetch_add(count, Ordering::Relaxed);
    }
}

pub(super) struct Instrument {
    pub(super) key: String,
    pub(super) unit: &'static str,
    pub(super) attributes: Map<String, Value>,
    pub(super) kind: InstrumentKind,
}

pub(super) enum InstrumentKind {
    Gauge(Arc<GaugeCell>),
    Counter {
        cell: Arc<CounterCell>,
        started_at: Timestamp,
    },
}

impl Instrument {
    /// The point for this row, or `None` for a gauge nobody set since the last row.
    pub(super) fn point(&self) -> Option<Value> {
        let (value, started_at) = match &self.kind {
            InstrumentKind::Gauge(cell) => {
                // JSON has no infinity: a gauge that cannot say a finite value says nothing.
                (Value::Number(Number::from_f64(cell.take()?)?), None)
            }
            InstrumentKind::Counter { cell, started_at } => (
                Value::from(cell.total.load(Ordering::Relaxed)),
                Some(*started_at),
            ),
        };
        Some(point(value, started_at, self.unit, self.attributes.clone()))
    }

    /// Whether every handle is gone, so only the scope holds the value.
    pub(super) fn is_dropped(&self) -> bool {
        match &self.kind {
            InstrumentKind::Gauge(cell) => Arc::strong_count(cell) == 1,
            InstrumentKind::Counter { cell, .. } => Arc::strong_count(cell) == 1,
        }
    }
}
