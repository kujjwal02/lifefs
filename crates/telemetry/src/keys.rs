//! Keys the crate reads or writes itself, spelled once. `tracing` macros take literal keys, so
//! call sites spell them too; the registry in `registry.rs` lists every key either way.

/// The call. A span with it starts the call's trace.
pub(crate) const CALL_ID: &str = "call.id";
/// The meeting a pipeline run works on.
pub(crate) const MEETING_ID: &str = "meeting.id";
/// The input revision a pipeline run reads. With `meeting.id` on the same span it starts the
/// run's trace.
pub(crate) const INPUT_REVISION: &str = "input.revision";

/// A trace id taken from an inbound W3C `traceparent` header. A span with it joins that trace.
pub(crate) const TRACE_ID: &str = "trace.id";

/// Why a flight recorder dump was written.
pub(crate) const RECORDER_REASON: &str = "recorder.reason";
/// On the `dump` line that ends a dump file grown to its cap: later dumps add nothing.
pub(crate) const RECORDER_IS_FILE_FULL: &str = "recorder.is_file_full";

/// Starts the drop count keys on a `dump` line, such as `telemetry.dropped.unknown_fields`.
pub(crate) const DROPPED_PREFIX: &str = "telemetry.dropped.";

/// What happened, on an event line.
pub(crate) const EVENT_NAME: &str = "event.name";
/// The `event.name` of the line a panic writes.
pub(crate) const PROCESS_PANIC: &str = "process.panic";
/// The `event.name` of the line that replaces a line over the size cap.
pub(crate) const LINE_OVER_CAP: &str = "log.line_over_cap";
pub(crate) const LINE_BYTES: &str = "log.line_bytes";

pub(crate) const EXCEPTION_MESSAGE: &str = "exception.message";
pub(crate) const EXCEPTION_STACKTRACE: &str = "exception.stacktrace";
pub(crate) const CODE_FILEPATH: &str = "code.filepath";
pub(crate) const CODE_LINENO: &str = "code.lineno";
pub(crate) const CODE_COLUMN: &str = "code.column";
pub(crate) const THREAD_NAME: &str = "thread.name";
