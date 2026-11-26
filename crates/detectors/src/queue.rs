//! The live feed: the detector lines a process logs, held until the host's next feed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::line_names::{AWAITED, EMITTED};

/// About 1 MB of lines. A second normally brings under 10.
const QUEUE_CAP: usize = 2048;

/// Encoded lines in arrival order. A telemetry sink fills it, so it never logs.
#[derive(Default)]
pub struct LineQueue {
    lines: Mutex<VecDeque<Vec<u8>>>,
    dropped: AtomicU64,
}

impl LineQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a log line with this `event.name` is a detector line.
    #[must_use]
    pub fn wants_event(event_name: &str) -> bool {
        EMITTED.contains(&event_name) || AWAITED.contains(&event_name)
    }

    /// Queues one encoded line. A full queue drops it and counts the drop.
    pub fn take(&self, line: &[u8]) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() >= QUEUE_CAP {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        } else {
            lines.push_back(line.to_vec());
        }
    }

    /// Takes every queued line, and how many the full queue dropped since the last drain.
    pub fn drain(&self) -> (Vec<Vec<u8>>, u64) {
        let lines = std::mem::take(&mut *self.lines.lock().unwrap_or_else(PoisonError::into_inner));
        (lines.into(), self.dropped.swap(0, Ordering::Relaxed))
    }
}
