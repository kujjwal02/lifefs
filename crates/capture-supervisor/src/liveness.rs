//! Whether a recording helper still makes progress: its heartbeat counters or its stem files.

use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A helper whose counters and files both stand still for this long is hung.
pub(crate) const HANG_LIMIT: Duration = Duration::from_secs(15);

pub(crate) struct Liveness {
    pub(crate) segment: u32,
    counter_total: u64,
    counters_moved_at: Instant,
    file_bytes: u64,
    files_grew_at: Instant,
}

impl Liveness {
    pub(crate) fn new(segment: u32) -> Self {
        let now = Instant::now();
        Self {
            segment,
            counter_total: 0,
            counters_moved_at: now,
            file_bytes: 0,
            files_grew_at: now,
        }
    }

    pub(crate) fn note_progress(&mut self, segment: u32, counter_total: u64) {
        if segment != self.segment || counter_total > self.counter_total {
            self.counters_moved_at = Instant::now();
        }
        self.segment = segment;
        self.counter_total = counter_total;
    }

    pub(crate) fn is_hung(&mut self, files: &[PathBuf]) -> bool {
        let file_bytes = files
            .iter()
            .filter_map(|file| std::fs::metadata(file).ok())
            .map(|metadata| metadata.len())
            .sum();
        let now = Instant::now();
        if file_bytes != self.file_bytes {
            self.file_bytes = file_bytes;
            self.files_grew_at = now;
        }
        now.duration_since(self.counters_moved_at) >= HANG_LIMIT
            && now.duration_since(self.files_grew_at) >= HANG_LIMIT
    }
}
