//! The huddle the reader waits to see again: one from an earlier run, or one it lost.

use lifefs_core::CallAdmission;

use crate::emitter::Emitter;
use crate::{ReaderState, Resume};

/// A huddle that waits for its window to show again.
pub(super) enum WaitingHuddle {
    /// The cursor an earlier run stored.
    Stored(Resume),
    /// A huddle this run lost while the outbox still refused some of its lines. The emitter keeps
    /// them, so the huddle continues with its id when its window shows again.
    Held(Emitter),
}

impl WaitingHuddle {
    pub(super) fn reader(&self) -> &ReaderState {
        match self {
            Self::Stored(resume) => &resume.reader,
            Self::Held(emitter) => emitter.state(),
        }
    }

    pub(super) fn admission(&self) -> CallAdmission {
        match self {
            Self::Stored(resume) => resume.admission,
            Self::Held(emitter) => emitter.admission(),
        }
    }
}
