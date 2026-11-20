//! Whether a live video process still makes progress, read from its heartbeats.

use std::time::{Duration, Instant};

use super::VideoTrack;

/// A process with no first frame this long after its `start` has failed. A window that shows
/// nothing yet still yields repeated frames once the stream runs, so this is generous.
const START_LIMIT: Duration = Duration::from_secs(30);
/// A recording process whose frame and fragment counts stand still this long is hung. The
/// process repeats the last frame of a still window, so its output count moves while it works.
const VIDEO_HANG_LIMIT: Duration = Duration::from_secs(15);

/// The heartbeat counters of one video process.
#[derive(Debug, Clone, Copy)]
pub(super) struct VideoLiveness {
    progress_total: u64,
    progressed_at: Instant,
}

impl VideoLiveness {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            progress_total: 0,
            progressed_at: now,
        }
    }

    /// Takes one heartbeat's frames handed back by the encoder and fragments written.
    pub(super) fn note_heartbeat(&mut self, frames_output: u64, fragments_written: u64) {
        let total = frames_output.saturating_add(fragments_written);
        if total > self.progress_total {
            self.progress_total = total;
            self.progressed_at = Instant::now();
        }
    }

    /// The first frame arrived: the hang limit counts from here, not from the start.
    pub(super) fn note_first_frame(&mut self) {
        self.progressed_at = Instant::now();
    }

    /// Whether the process in `track` has gone too long without progress.
    pub(super) fn is_stuck(&self, track: VideoTrack, now: Instant) -> bool {
        let limit = match track {
            // A rebuild has its own limit in the process, which then reports an error.
            VideoTrack::Starting | VideoTrack::Stalled => START_LIMIT,
            VideoTrack::Recording => VIDEO_HANG_LIMIT,
            VideoTrack::Off | VideoTrack::Restarting { .. } | VideoTrack::Failed => return false,
        };
        now.duration_since(self.progressed_at) >= limit
    }
}
