//! The "Pause all sources" item: what it says and which way a click switches.

use crate::device_pauses::DevicePauses;

/// What the pause item says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseLabel {
    PauseAll,
    /// The last pause or resume could not write the outbox, so nothing changed on this Mac.
    PauseFailed,
    ResumeAll,
    ResumeFailed,
}

impl PauseLabel {
    pub(crate) const fn is_resume(self) -> bool {
        match self {
            Self::PauseAll | Self::PauseFailed => false,
            Self::ResumeAll | Self::ResumeFailed => true,
        }
    }

    pub(crate) const fn is_failed(self) -> bool {
        match self {
            Self::PauseFailed | Self::ResumeFailed => true,
            Self::PauseAll | Self::ResumeAll => false,
        }
    }

    /// The label for the pauses now. `is_failed` says the last switch did not write.
    #[must_use]
    pub fn of(pauses: &DevicePauses, is_failed: bool) -> Self {
        match (pauses.is_all_paused(), is_failed) {
            (false, false) => Self::PauseAll,
            (false, true) => Self::PauseFailed,
            (true, false) => Self::ResumeAll,
            (true, true) => Self::ResumeFailed,
        }
    }
}
