//! Which fields a line may carry, applied as the layers collect them.
//!
//! - A key that names a token, secret, key or authorization is dropped, whatever the registry
//!   says (mrec's rule). A number under a registered `Count` key, such as
//!   `gen_ai.usage.input_tokens`, is kept: a count cannot hold a credential.
//! - A key the registry does not hold is dropped and counted. A debug build stops on one from a
//!   workspace crate, so it is fixed before release. A dependency's unknown keys are only dropped.
//! - A `Text` value is kept apart: it goes only to the local text file, never to the daily log
//!   or the recorder.
//! - A value holds at most 4 KiB and a line at most 64 fields.

use std::path::Path;

use serde_json::{Map, Value};
use tracing::Metadata;
use tracing::field::{Field, Visit};

use crate::drop_count::{Dropped, count};
use crate::registry::{FieldClass, lookup};

const SECRET_WORDS: [&str; 4] = ["token", "secret", "key", "authorization"];
const MAX_VALUE_BYTES: usize = 4096;
pub(crate) const MAX_FIELDS_PER_LINE: usize = 64;

/// Whose code wrote a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Workspace,
    Dependency,
}

impl Origin {
    // Cargo passes rustc a relative source path for a workspace member and an absolute one for a
    // registry or git dependency, so `file!()` tells them apart with no list of crate names to
    // keep up to date. A `log` crate record has no file and counts as a dependency's.
    pub(crate) fn of(metadata: &Metadata<'_>) -> Self {
        let is_workspace = metadata
            .file()
            .is_some_and(|file| Path::new(file).is_relative());
        if is_workspace {
            Self::Workspace
        } else {
            Self::Dependency
        }
    }
}

/// Collects fields into attributes and takes `message` out as the body.
pub(crate) struct FieldCollector {
    origin: Origin,
    pub(crate) body: Option<String>,
    /// Fields the daily log and the recorder may hold.
    pub(crate) attributes: Map<String, Value>,
    /// `Text` fields, for the text file only.
    pub(crate) text: Map<String, Value>,
    /// The target of a `log` crate record, which `tracing` hides behind its own.
    pub(crate) log_target: Option<String>,
}

impl FieldCollector {
    pub(crate) fn new(origin: Origin) -> Self {
        Self {
            origin,
            body: None,
            attributes: Map::new(),
            text: Map::new(),
            log_target: None,
        }
    }

    fn put(&mut self, field: &Field, value: Value) {
        match field.name() {
            "message" => {
                self.body = Some(value_text(value));
            }
            "log.target" => {
                if let Value::String(text) = value {
                    self.log_target = Some(text);
                }
            }
            // Where a `log` record came from in the dependency's source: noise for this app.
            "log.module_path" | "log.file" | "log.line" => {}
            name => self.put_attribute(name, value),
        }
    }

    fn put_attribute(&mut self, name: &str, value: Value) {
        let spec = lookup(name);
        let is_registered_count =
            spec.is_some_and(|spec| spec.class == FieldClass::Count) && value.is_number();
        if is_secret(name) && !is_registered_count {
            count(Dropped::SecretField);
            return;
        }
        let Some(spec) = spec else {
            count(Dropped::UnknownField);
            debug_assert!(
                self.origin == Origin::Dependency,
                "log field `{name}` is not in the telemetry registry"
            );
            return;
        };
        match spec.class {
            FieldClass::Text => {
                self.text.insert(name.to_owned(), value);
            }
            FieldClass::Id
            | FieldClass::Code
            | FieldClass::Count
            | FieldClass::DurationMs
            | FieldClass::Bytes
            | FieldClass::Version
            | FieldClass::Timestamp
            | FieldClass::Measure
            | FieldClass::PathRedacted => {
                self.attributes.insert(name.to_owned(), value);
            }
        }
    }
}

/// The value as a line shows it: a string as is, any other value in JSON.
pub(crate) fn value_text(value: Value) -> String {
    if let Value::String(text) = value {
        return text;
    }
    value.to_string()
}

fn is_secret(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
}

/// Keeps the first 64 fields in key order and counts the rest.
pub(crate) fn cap_fields(attributes: &mut Map<String, Value>) {
    while attributes.len() > MAX_FIELDS_PER_LINE {
        let Some(last) = attributes.keys().next_back().cloned() else {
            return;
        };
        attributes.remove(&last);
        count(Dropped::FieldOverCap);
    }
}

/// `value` cut to at most `max_bytes`, on a character boundary.
pub(crate) fn truncated(value: &str, max_bytes: usize) -> String {
    let mut end = value.len().min(max_bytes);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.get(..end).unwrap_or_default().to_owned()
}

impl Visit for FieldCollector {
    fn record_f64(&mut self, field: &Field, value: f64) {
        let number = serde_json::Number::from_f64(value)
            .map_or_else(|| Value::String(value.to_string()), Value::Number);
        self.put(field, number);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.put(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, Value::Bool(value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, Value::String(truncated(value, MAX_VALUE_BYTES)));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.put(
            field,
            Value::String(truncated(&value.to_string(), MAX_VALUE_BYTES)),
        );
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.put(field, Value::String(bounded_debug(value)));
    }
}

// Stops formatting at the cap, so a huge `Debug` value costs no more than 4 KiB.
fn bounded_debug(value: &dyn std::fmt::Debug) -> String {
    use std::fmt::Write as _;
    struct Bounded(String);
    impl std::fmt::Write for Bounded {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            let remaining = MAX_VALUE_BYTES.saturating_sub(self.0.len());
            self.0.push_str(&truncated(text, remaining));
            if text.len() > remaining {
                return Err(std::fmt::Error);
            }
            Ok(())
        }
    }
    let mut output = Bounded(String::new());
    // An error here only means the cap was reached.
    let _capped = write!(output, "{value:?}");
    output.0
}
