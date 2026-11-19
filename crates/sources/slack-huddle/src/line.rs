//! The wire shape of one huddle observation body: a thing the huddle watcher saw in Slack's
//! huddle window.

use jiff::Timestamp;
use lifefs_core::HuddleHealth;
use serde::Deserialize;

/// The line format version, written on the `started` line.
pub const SCHEMA: u32 = 1;

/// The channel of a huddle. `Withheld` when the huddle started while capture was stopped or
/// paused, which the reader writes as `null`. An empty string, which an earlier build wrote, reads
/// as `Withheld` too.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "Option<String>")]
pub enum Channel {
    Withheld,
    Named(String),
}

impl Channel {
    #[must_use]
    pub fn into_name(self) -> Option<String> {
        match self {
            Self::Named(name) => Some(name),
            Self::Withheld => None,
        }
    }
}

impl From<Option<String>> for Channel {
    fn from(name: Option<String>) -> Self {
        match name {
            Some(name) if !name.is_empty() => Self::Named(name),
            Some(_) | None => Self::Withheld,
        }
    }
}

/// One body of a huddle. The wire form has an `event` field; `read_lines` nests the line under
/// it first, because serde loses the field path inside a tagged enum.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HuddleLine {
    /// The first line. `channel`, `window_title` and `workspace` are withheld when the huddle
    /// started while capture was stopped or paused; a `titled` line then gives them.
    Started {
        schema: u32,
        seen_at: Timestamp,
        slack_version: String,
        layout_profile: String,
        window_title: Option<String>,
        channel: Channel,
        workspace: Option<String>,
    },
    Health {
        seen_at: Timestamp,
        state: HuddleHealth,
        reason: String,
    },
    /// The huddle's real title, sent at the first recording after a `started` line with none.
    Titled {
        seen_at: Timestamp,
        window_title: String,
        channel: String,
        /// Absent on a line an earlier build wrote.
        #[serde(default)]
        workspace: Option<String>,
    },
    /// A participant tile appeared.
    Tile {
        seen_at: Timestamp,
        slack_user_id: String,
        name: String,
        is_self: bool,
    },
    /// A participant tile disappeared.
    TileGone {
        seen_at: Timestamp,
        slack_user_id: String,
    },
    /// The panel header names the caption language, such as "English (US)".
    Language {
        seen_at: Timestamp,
        language: String,
    },
    /// A caption row appeared or its text grew. The last text for a row id is final.
    Row {
        seen_at: Timestamp,
        row: String,
        speaker: String,
        text: String,
        /// The row was already in the panel when the watch attached, so `seen_at` is not when
        /// it was said.
        backlog: bool,
    },
    /// A line of the fading caption overlay, read only while the caption panel is missing.
    Overlay {
        seen_at: Timestamp,
        speaker: String,
        text: String,
    },
    /// A layout profile matched the huddle window after the start, replacing the one on the
    /// `started` line.
    LayoutProfile {
        seen_at: Timestamp,
        layout_profile: String,
    },
    /// The watcher pressed the Captions tab to show the caption panel.
    CaptionsTabPressed {
        seen_at: Timestamp,
    },
    /// The user stopped recording the huddle. No row or overlay line is stored until
    /// `recording_resumed`.
    RecordingStopped {
        seen_at: Timestamp,
    },
    RecordingResumed {
        seen_at: Timestamp,
    },
    /// Sent every 60 s while the huddle is open and recording, so the server can tell a quiet
    /// huddle from one the reader lost.
    Heartbeat {
        seen_at: Timestamp,
    },
    /// The reader stopped following the huddle, for `cause`.
    Ended {
        seen_at: Timestamp,
        /// A line from a reader before causes was a closed window.
        #[serde(default = "HuddleEndCause::window_closed")]
        cause: HuddleEndCause,
    },
}

/// Why the reader stopped following a huddle. Only `WindowClosed` is the person leaving
/// (decision 55); `Lost` is a drop: Slack or the Accessibility permission went away and the
/// window did not show again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HuddleEndCause {
    WindowClosed,
    Lost,
}

impl HuddleEndCause {
    const fn window_closed() -> Self {
        Self::WindowClosed
    }
}

impl HuddleLine {
    #[must_use]
    pub fn seen_at(&self) -> Timestamp {
        match self {
            HuddleLine::Started { seen_at, .. }
            | HuddleLine::Health { seen_at, .. }
            | HuddleLine::Titled { seen_at, .. }
            | HuddleLine::Tile { seen_at, .. }
            | HuddleLine::TileGone { seen_at, .. }
            | HuddleLine::Language { seen_at, .. }
            | HuddleLine::Row { seen_at, .. }
            | HuddleLine::Overlay { seen_at, .. }
            | HuddleLine::LayoutProfile { seen_at, .. }
            | HuddleLine::CaptionsTabPressed { seen_at }
            | HuddleLine::RecordingStopped { seen_at }
            | HuddleLine::RecordingResumed { seen_at }
            | HuddleLine::Heartbeat { seen_at }
            | HuddleLine::Ended { seen_at, .. } => *seen_at,
        }
    }
}
