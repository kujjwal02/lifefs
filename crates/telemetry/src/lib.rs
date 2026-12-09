//! Telemetry for every lifefs process: the server, the CLI and the desktop. Each process calls
//! [`init`] once, first thing.
//!
//! Lines follow the OpenTelemetry log data model without the OpenTelemetry SDK: a severity, a UTC
//! timestamp, a body, attributes with registry keys, and a `trace_id` and `span_id` inside a call
//! or a pipeline run. A call's trace id is derived from its `call.id`, so every process that logs
//! the call joins the same trace with no id passed around. [`spans`] makes the spans that start
//! a trace.
//!
//! The field registry is the only list of keys a line may carry. Each key has a class, and the
//! class decides where the value may go: `Text` values reach only the local text file. Unknown
//! keys and keys that name a token, secret, key or authorization are dropped and counted.
//!
//! Sinks:
//!
//! - The log file, `logs/<service>-<UTC date>.jsonl`, 0600, at INFO. A service keeps 14 days and
//!   at most 1 GB. Debug mode turns the level to DEBUG through [`debug_mode::DebugModeSwitch`].
//! - The flight recorder: the last 10 minutes or 8 MB of DEBUG lines, in memory, written out by
//!   [`dump_recorder`].
//! - A panic writes one fsynced FATAL line, then dumps the recorder.
//! - The line tap: a copy of each line whose `event.name` the installed reader wants, at any
//!   level, through [`install_line_tap`]. The desktop's detectors read it. [`offer_line`] adds
//!   the wanted lines of another process's log file, which [`log_follow`] reads.
//!
//! [`timeline::Timeline`] reads the files back for `lifefs debug timeline`. See
//! `docs/telemetry.md`.

mod call_log_key;
pub mod debug_mode;
mod drop_count;
pub mod env;
mod field_policy;
mod init;
mod keys;
mod line;
mod log_file;
pub mod log_follow;
pub mod metrics;
mod panic_hook;
pub mod parsed;
mod private_file;
mod recorder;
mod registry;
mod resource;
mod span_context;
pub mod spans;
mod tap;
pub mod timeline;
pub mod trace;

pub use call_log_key::{CallLogKey, CallLogKeyError};
pub use drop_count::{DropCounts, drop_counts};
pub use init::{
    FileLevel, FileLevelHandle, InitError, LogSink, TelemetryConfig, dump_recorder,
    dump_recorder_in_dump_folder, dump_recorder_into, init, prune_own_dump_folder,
};
pub use log_file::newest_log_file;
pub use panic_hook::take_panic_place;
pub use recorder::{DumpError, DumpReason};
pub use registry::{FieldClass, FieldSpec, KeyCheck, check_key, fields, lookup};
pub use resource::{Service, ServiceError};
pub use tap::{TapAlreadyInstalled, TappedLines, WantsEvent, install_line_tap, offer_line};
