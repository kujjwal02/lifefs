//! How a call's long audio outage ended. The capture supervisor logs it on `capture.audio.back`
//! and the detectors read it, so both name the end with this one type.

use std::fmt;

use serde::{Deserialize, Serialize};

/// What ended a long audio outage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum AudioOutageEnd {
    /// A helper recorded for the steady run.
    Recorded,
    /// The user paused the call.
    Paused,
    /// The call's capture stopped: the user stopped it or the call ended.
    Stopped,
}

impl AudioOutageEnd {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }
}

impl fmt::Display for AudioOutageEnd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
