//! Whether the audio helper process has a supervisor-reported outage. The supervisor proved the
//! recovery for 60 s before it logged `capture.audio.back`, so no proving happens here.

use capture_protocol::AudioOutageEnd;
use jiff::Timestamp;

/// The audio helper process.
///
/// | From | Event | To |
/// |---|---|---|
/// | any | `capture.audio.down`, outage since `t` | `Down { since: t }` |
/// | any | `capture.audio.back` with any outage end | `Running` |
/// | any | `call.recording_stopped`, `call.ended` | `Running` |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioRun {
    Running,
    Down { since: Timestamp },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioRunEvent {
    Down { since: Timestamp },
    Back(AudioOutageEnd),
    Stopped,
}

impl AudioRun {
    /// The run after `event`. Pure.
    pub(crate) fn step(event: AudioRunEvent) -> Self {
        match event {
            AudioRunEvent::Down { since } => Self::Down { since },
            AudioRunEvent::Back(
                AudioOutageEnd::Recorded | AudioOutageEnd::Paused | AudioOutageEnd::Stopped,
            )
            | AudioRunEvent::Stopped => Self::Running,
        }
    }

    /// When the outage in view began.
    pub(crate) fn down_since(self) -> Option<Timestamp> {
        match self {
            Self::Running => None,
            Self::Down { since } => Some(since),
        }
    }
}
