//! The huddle from an earlier run that the reader waits to see again.

use lifefs_core::CallAdmission;

use crate::lifecycle::{self, DiscoveryEvent, HuddlePhase};
use crate::{ReaderState, Resume};

/// A huddle an earlier run stored, waiting for its window to show again. Its window is missed
/// from the start, so it ends on the same rule as a live huddle's window: one failed read or a
/// busy Slack must not end it.
pub(super) struct WaitingHuddle {
    pub(super) resume: Resume,
    phase: HuddlePhase,
}

impl WaitingHuddle {
    pub(super) const fn new(resume: Resume) -> Self {
        Self {
            resume,
            phase: HuddlePhase::WindowMissed { polls: 0 },
        }
    }

    pub(super) const fn reader(&self) -> &ReaderState {
        &self.resume.reader
    }

    pub(super) const fn admission(&self) -> CallAdmission {
        self.resume.admission
    }

    /// Notes a window list Slack gave without the huddle, and returns the phase after it. The
    /// sidebar is not read: a waiting huddle continues only through its window.
    pub(super) fn miss(&mut self) -> HuddlePhase {
        self.phase = lifecycle::step(
            self.phase,
            DiscoveryEvent::WindowNotFound {
                is_still_in_huddle: false,
            },
        );
        self.phase
    }
}
