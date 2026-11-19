//! The lines a tracker produced since the reader last took them.

use jiff::Timestamp;

use crate::line::HuddleLine;

#[derive(Debug, Default)]
pub(super) struct LineBuffer {
    lines: Vec<HuddleLine>,
    is_recording_stopped: bool,
}

impl LineBuffer {
    /// Adds `line`, except a caption or heartbeat line while the user has recording stopped.
    pub(super) fn append(&mut self, line: HuddleLine) {
        let is_recording_only = matches!(
            line,
            HuddleLine::Row { .. } | HuddleLine::Overlay { .. } | HuddleLine::Heartbeat { .. }
        );
        if is_recording_only && self.is_recording_stopped {
            return;
        }
        self.lines.push(line);
    }

    /// Adds a stop or a resume line when the user's choice changes. Returns whether it changed.
    pub(super) fn set_recording_stopped(&mut self, is_stopped: bool, seen_at: Timestamp) -> bool {
        if self.is_recording_stopped == is_stopped {
            return false;
        }
        self.lines.push(if is_stopped {
            HuddleLine::RecordingStopped { seen_at }
        } else {
            HuddleLine::RecordingResumed { seen_at }
        });
        self.is_recording_stopped = is_stopped;
        true
    }

    pub(super) fn take(&mut self) -> Vec<HuddleLine> {
        std::mem::take(&mut self.lines)
    }
}
