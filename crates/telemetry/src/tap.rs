//! The live feed: one in-process reader, the desktop's detectors, gets a copy of chosen log lines
//! as the layer encodes them.
//!
//! The layer hands a line over with a `try_send` on a bounded channel, so a slow or stopped
//! reader never holds up a log writer. A line that finds the channel full or its reader gone is
//! dropped and counted in `telemetry.dropped.tap_lines`.
//!
//! The tap holds every line encoded, as written: a parsed line takes several times the bytes,
//! and a stalled reader lets the channel fill.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

use serde_json::{Map, Value};

use crate::drop_count::{Dropped, count};
use crate::keys;
use crate::parsed::{Line, LineError, parse_line};

static INSTALLED_TAP: OnceLock<LineTap> = OnceLock::new();

/// Whether a log line with this `event.name` goes to the tap.
pub type WantsEvent = fn(event_name: &str) -> bool;

/// The key and opening quote of a line's `event.name` attribute, as the layer encodes it.
const EVENT_NAME_FIELD: &[u8] = b"\"event.name\":\"";

/// A line the tap holds, encoded. The reader parses it once.
enum HeldLine {
    /// From this process's layer, which tested its `event.name` already.
    Own(Vec<u8>),
    /// From another process's file. A byte search let it through; the reader's parse decides.
    Offered(Vec<u8>),
}

struct LineTap {
    wants_event: WantsEvent,
    lines: SyncSender<HeldLine>,
}

impl LineTap {
    fn wants_event(&self, event_name: &str) -> bool {
        (self.wants_event)(event_name)
    }

    /// Hands one encoded line over, or drops it. Runs inside the layer, so it never logs.
    fn take(&self, line: HeldLine) {
        match self.lines.try_send(line) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                count(Dropped::TapLine);
            }
        }
    }
}

/// The reader's end of the tap: parsed log lines, in the order the process logged them.
pub struct TappedLines {
    lines: Receiver<HeldLine>,
}

impl TappedLines {
    /// Every line the tap holds now, each parsed once. Never waits. An offered line that does
    /// not parse as a log line with a wanted `event.name` is left out, not reported.
    #[must_use]
    pub fn drain(&self) -> Vec<Result<Line, LineError>> {
        self.lines
            .try_iter()
            .filter_map(|held| match held {
                HeldLine::Own(encoded) => Some(parse_line(&encoded)),
                HeldLine::Offered(encoded) => {
                    let parsed = parse_line(&encoded).ok()?;
                    is_wanted_log(&parsed).then_some(Ok(parsed))
                }
            })
            .collect()
    }
}

/// A process installs one tap; a second reader would split the feed.
#[derive(Debug, thiserror::Error)]
#[error("a line tap is already installed in this process")]
pub struct TapAlreadyInstalled;

/// Installs the process's line tap. `capacity` is the most lines it holds before it drops; the
/// reader should drain it well before that.
///
/// # Errors
///
/// [`TapAlreadyInstalled`] on a second call.
pub fn install_line_tap(
    wants_event: WantsEvent,
    capacity: usize,
) -> Result<TappedLines, TapAlreadyInstalled> {
    let (sender, receiver) = sync_channel(capacity);
    INSTALLED_TAP
        .set(LineTap {
            wants_event,
            lines: sender,
        })
        .map_err(|_second| TapAlreadyInstalled)?;
    Ok(TappedLines { lines: receiver })
}

/// Copies a log line to the tap when it wants the line's `event.name`, whatever the file's
/// level: a DEBUG detector line, as the audio level, still reaches the detectors.
pub(crate) fn tap_line(attributes: &Map<String, Value>, encoded: &[u8]) {
    let Some(tap) = INSTALLED_TAP.get() else {
        return;
    };
    if let Some(Value::String(event_name)) = attributes.get(keys::EVENT_NAME)
        && tap.wants_event(event_name)
    {
        tap.take(HeldLine::Own(encoded.to_vec()));
    }
}

/// Copies a line read from another process's log file to the tap when it wants the line's
/// `event.name`, so the reader gets the lines of both processes through one channel. A line
/// that does not parse as a log line is not wanted. Drops count as the layer's do.
pub fn offer_line(line: &[u8]) {
    let Some(tap) = INSTALLED_TAP.get() else {
        return;
    };
    // Most host lines are not wanted; a byte search skips their parse.
    if may_name_wanted_event(tap, line) {
        tap.take(HeldLine::Offered(line.to_vec()));
    }
}

/// Whether some `event.name` in the encoded line is one the tap wants. A name with an escape in
/// it is let through for the parse to decide, so no wanted line is missed.
fn may_name_wanted_event(tap: &LineTap, line: &[u8]) -> bool {
    let mut rest = line;
    while let Some(field_at) = rest
        .windows(EVENT_NAME_FIELD.len())
        .position(|window| window == EVENT_NAME_FIELD)
    {
        let Some(value) = rest.get(field_at.saturating_add(EVENT_NAME_FIELD.len())..) else {
            return false;
        };
        let Some(value_end) = value.iter().position(|byte| *byte == b'"') else {
            return false;
        };
        let name = value.get(..value_end).unwrap_or_default();
        if name.contains(&b'\\')
            || std::str::from_utf8(name).is_ok_and(|name| tap.wants_event(name))
        {
            return true;
        }
        rest = value;
    }
    false
}

/// Whether an offered line is a log line whose `event.name` the tap wants.
fn is_wanted_log(parsed: &Line) -> bool {
    let Some(tap) = INSTALLED_TAP.get() else {
        return false;
    };
    match &parsed.entry {
        crate::parsed::Entry::Log(entry) => entry
            .event_name()
            .is_some_and(|event_name| tap.wants_event(event_name)),
        crate::parsed::Entry::Resource(_)
        | crate::parsed::Entry::Dump { .. }
        | crate::parsed::Entry::Span(_)
        | crate::parsed::Entry::Metric(_)
        | crate::parsed::Entry::Env(_) => false,
    }
}
