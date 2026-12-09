//! The live feed: one in-process reader, the desktop's detectors, gets a copy of chosen log lines
//! as the layer encodes them.
//!
//! The layer hands a line over with a `try_send` on a bounded channel, so a slow or stopped
//! reader never holds up a log writer. A line that finds the channel full or its reader gone is
//! dropped and counted in `telemetry.dropped.tap_lines`.

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

use serde_json::{Map, Value};

use crate::drop_count::{Dropped, count};
use crate::keys;

static INSTALLED_TAP: OnceLock<LineTap> = OnceLock::new();

/// Whether a log line with this `event.name` goes to the tap.
pub type WantsEvent = fn(event_name: &str) -> bool;

struct LineTap {
    wants_event: WantsEvent,
    lines: SyncSender<Vec<u8>>,
}

impl LineTap {
    fn wants_event(&self, event_name: &str) -> bool {
        (self.wants_event)(event_name)
    }

    /// Hands one encoded line over, or drops it. Runs inside the layer, so it never logs.
    fn take(&self, line: Vec<u8>) {
        match self.lines.try_send(line) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                count(Dropped::TapLine);
            }
        }
    }
}

/// The reader's end of the tap: encoded JSON lines, each ending in its newline, in the order the
/// process logged them.
pub struct TappedLines {
    lines: Receiver<Vec<u8>>,
}

impl TappedLines {
    /// Every line the tap holds now. Never waits.
    #[must_use]
    pub fn drain(&self) -> Vec<Vec<u8>> {
        self.lines.try_iter().collect()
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
        tap.take(encoded.to_vec());
    }
}

/// Copies a line read from another process's log file to the tap when it wants the line's
/// `event.name`, so the reader gets the lines of both processes through one channel. A line
/// that does not parse as a log line is not wanted. Drops count as the layer's do.
pub fn offer_line(line: Vec<u8>) {
    let Some(tap) = INSTALLED_TAP.get() else {
        return;
    };
    let is_wanted = match crate::parsed::parse_line(&line) {
        Ok(parsed) => match &parsed.entry {
            crate::parsed::Entry::Log(entry) => entry
                .event_name()
                .is_some_and(|event_name| tap.wants_event(event_name)),
            crate::parsed::Entry::Resource(_)
            | crate::parsed::Entry::Dump { .. }
            | crate::parsed::Entry::Span(_)
            | crate::parsed::Entry::Metric(_)
            | crate::parsed::Entry::Env(_) => false,
        },
        Err(_unparsed) => false,
    };
    if is_wanted {
        tap.take(line);
    }
}
