//! The two ids a call has in its lines.

/// A call's key: its trace id. The telemetry layer derives it from `call.id`, so every line of
/// a call carries it and a report without its fields keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TraceKey(String);

impl TraceKey {
    #[must_use]
    pub fn new(trace_id: &str) -> Self {
        Self(trace_id.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The value of a line's `call.id`: the keyed hash of the call key. Every detector line of a
/// call logs this id, never the ULID the desktop makes when it detects the call. A line with
/// the ULID would open a second slot for the same call, and `call.ended` and the user's stop
/// would never reach the capture rules of the first.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CallLogId(String);

impl CallLogId {
    #[must_use]
    pub fn new(call_id: &str) -> Self {
        Self(call_id.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
