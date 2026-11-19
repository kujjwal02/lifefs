//! The lines a tracker produced since the reader last took them.

use jiff::Timestamp;

use crate::Capture;
use crate::line::HuddleLine;

#[derive(Debug)]
pub(super) struct LineBuffer {
    lines: Vec<HuddleLine>,
    capture: Capture,
}

impl LineBuffer {
    /// A buffer that starts in `capture`, so a huddle that opens while the user has capture
    /// paused or stopped never takes a content line first.
    pub(super) const fn new(capture: Capture) -> Self {
        Self {
            lines: Vec::new(),
            capture,
        }
    }

    /// Adds `line`, except a content line while the user has the huddle stopped or paused.
    pub(super) fn append(&mut self, line: HuddleLine) {
        if line.is_content() && !self.is_recording() {
            return;
        }
        self.lines.push(line);
    }

    pub(super) const fn is_recording(&self) -> bool {
        match self.capture {
            Capture::Recording => true,
            Capture::Stopped | Capture::Paused => false,
        }
    }

    /// Adds a stop or a resume line when the user's own Stop changes; a source pause adds none.
    /// Returns whether the capture changed.
    pub(super) fn set_capture(&mut self, capture: Capture, seen_at: Timestamp) -> bool {
        if self.capture == capture {
            return false;
        }
        let was_stopped = self.capture == Capture::Stopped;
        let is_stopped = capture == Capture::Stopped;
        if is_stopped && !was_stopped {
            self.lines.push(HuddleLine::RecordingStopped { seen_at });
        } else if was_stopped && !is_stopped {
            self.lines.push(HuddleLine::RecordingResumed { seen_at });
        }
        self.capture = capture;
        true
    }

    pub(super) fn take(&mut self) -> Vec<HuddleLine> {
        std::mem::take(&mut self.lines)
    }
}
