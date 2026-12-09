//! The panic hook: one FATAL line in the day's log file, fsynced before the process goes on to
//! unwind or abort, as mrec wrote it. The line carries where the panic happened and on which
//! thread. The panic message and the backtrace are `Text`: they go to the text file, fsynced too.
//! Then the recorder is dumped when the process set a dump folder.
//!
//! The hook writes through its own file handles, never through a sink: the panic may have
//! happened inside one, holding its lock.

use std::cell::RefCell;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::field_policy::truncated;
use crate::init::dump_recorder_into;
use crate::keys;
use crate::line::{LogLine, RecordKind, encode_capped, is_inside_sink};
use crate::log_file::daily_file_path;
use crate::private_file::{create_folder, open_append, redacted_path};
use crate::recorder::DumpReason;
use crate::resource::{Resource, Service};

const FATAL_TEXT: &str = "FATAL";
const FATAL_NUMBER: u8 = 21;
const MAX_MESSAGE_BYTES: usize = 4096;
/// Leaves room for the message under the 16 KiB line cap.
const MAX_STACKTRACE_BYTES: usize = 8 * 1024;
const MAX_THREAD_NAME_BYTES: usize = 128;

thread_local! {
    /// Where the last panic on this thread happened, for a caller that catches the unwind and
    /// must name the place without the message, which can quote content.
    static LAST_PANIC_PLACE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The `<file>:<line>` of the last panic on the calling thread, once. It is `None` when no
/// panic ran since the last call or the process installed no hook. Call it right after
/// `catch_unwind` on the thread that ran the panicking code.
#[must_use]
pub fn take_panic_place() -> Option<String> {
    LAST_PANIC_PLACE.with(|place| place.borrow_mut().take())
}

pub(crate) struct PanicTarget {
    pub(crate) service: Service,
    /// `None` when the process logs to stderr.
    pub(crate) log_dir: Option<PathBuf>,
    pub(crate) text_dir: Option<PathBuf>,
    pub(crate) panic_dump_dir: Option<PathBuf>,
    pub(crate) resource: Arc<Resource>,
}

pub(crate) fn install_panic_hook(target: PanicTarget) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let place = panic
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()));
        LAST_PANIC_PLACE.with(|slot| *slot.borrow_mut() = place);
        target.record(panic);
        // The default hook still prints the panic to stderr.
        default_hook(panic);
    }));
}

impl PanicTarget {
    fn record(&self, panic: &PanicHookInfo<'_>) {
        let at = Timestamp::now();
        let attributes = panic_attributes(panic);
        let line = LogLine {
            record: RecordKind::Log,
            timestamp: at,
            severity_text: FATAL_TEXT,
            severity_number: FATAL_NUMBER,
            body: "panic",
            service_name: self.resource.service_name,
            instance_id: &self.resource.instance_id,
            scope: "panic",
            trace_id: None,
            span_id: None,
            span: None,
            attributes: &attributes,
        };
        match &self.log_dir {
            Some(dir) => {
                let path = daily_file_path(dir, self.service, at);
                report_failure(append_synced(&path, &encode_capped(&line)));
            }
            None => {
                let _unreported = std::io::stderr().lock().write_all(&encode_capped(&line));
            }
        }
        if let Some(text_dir) = &self.text_dir {
            let mut with_text = attributes.clone();
            with_text.extend(panic_text(panic));
            let text_line = LogLine {
                attributes: &with_text,
                ..line
            };
            let path = daily_file_path(text_dir, self.service, at);
            report_failure(append_synced(&path, &encode_capped(&text_line)));
        }
        // A dump would wait on the ring's lock if the panic happened inside a sink.
        if let Some(dir) = &self.panic_dump_dir
            && !is_inside_sink()
        {
            // The pid keeps apart two processes of one service that panic in the same second.
            let folder = dir.join(format!(
                "panic-{}-{}-{}",
                at.strftime("%Y%m%dT%H%M%SZ"),
                self.service.name(),
                std::process::id()
            ));
            if let Err(error) = dump_recorder_into(&folder, DumpReason::Panic) {
                let _unreported = writeln!(
                    std::io::stderr(),
                    "could not dump the flight recorder: {error}"
                );
            }
        }
    }
}

fn panic_attributes(panic: &PanicHookInfo<'_>) -> Map<String, Value> {
    let mut attributes = Map::new();
    attributes.insert(
        keys::EVENT_NAME.to_owned(),
        Value::String(keys::PROCESS_PANIC.to_owned()),
    );
    if let Some(location) = panic.location() {
        attributes.insert(
            keys::CODE_FILEPATH.to_owned(),
            Value::String(redacted_path(Path::new(location.file()))),
        );
        attributes.insert(keys::CODE_LINENO.to_owned(), Value::from(location.line()));
        attributes.insert(keys::CODE_COLUMN.to_owned(), Value::from(location.column()));
    }
    let thread = std::thread::current();
    attributes.insert(
        keys::THREAD_NAME.to_owned(),
        Value::String(truncated(
            thread.name().unwrap_or("unnamed"),
            MAX_THREAD_NAME_BYTES,
        )),
    );
    attributes
}

fn panic_text(panic: &PanicHookInfo<'_>) -> Map<String, Value> {
    let message = panic.payload_as_str().map_or_else(
        || "non-text panic".to_owned(),
        |text| truncated(text, MAX_MESSAGE_BYTES),
    );
    let stacktrace = std::backtrace::Backtrace::force_capture().to_string();
    let mut text = Map::new();
    text.insert(keys::EXCEPTION_MESSAGE.to_owned(), Value::String(message));
    text.insert(
        keys::EXCEPTION_STACKTRACE.to_owned(),
        Value::String(truncated(&stacktrace, MAX_STACKTRACE_BYTES)),
    );
    text
}

// The line is on disk when this returns, so an abort right after keeps it.
fn append_synced(path: &Path, line: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        create_folder(folder)?;
    }
    let mut file = open_append(path)?;
    file.write_all(line)?;
    file.sync_all()
}

fn report_failure(written: std::io::Result<()>) {
    if let Err(error) = written {
        let _unreported = writeln!(std::io::stderr(), "could not write the panic line: {error}");
    }
}
