//! Gauges a probe reads together, such as the host sample, set into a scope by name.

use std::collections::HashMap;

use super::{Gauge, MetricsScope};

/// A point's attribute names and values, each from a closed set.
pub type GaugeAttributes = Vec<(&'static str, &'static str)>;

/// One gauge's value from a probe.
#[derive(Debug, Clone)]
pub struct GaugeSample {
    pub name: &'static str,
    pub unit: &'static str,
    pub attributes: GaugeAttributes,
    pub value: f64,
}

/// A scope's gauges for a probe's samples, each made the first time it shows up.
#[derive(Default)]
pub struct GaugeSet {
    gauges: HashMap<(&'static str, GaugeAttributes), Gauge>,
}

impl GaugeSet {
    pub fn set_all(&mut self, scope: &MetricsScope, samples: &[GaugeSample]) {
        for sample in samples {
            self.gauges
                .entry((sample.name, sample.attributes.clone()))
                .or_insert_with(|| scope.gauge(sample.name, sample.unit, &sample.attributes))
                .set(sample.value);
        }
    }
}
