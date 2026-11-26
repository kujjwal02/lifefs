//! One line per thing the watcher saw in Slack's huddle window. Each line is the body of one
//! observation the reader hands to the outbox.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// The line format version, written on the `started` line.
pub const SCHEMA: u32 = 1;

/// Why the reader stopped following a huddle. Only `WindowClosed` says the person left
/// (decision 55); `Lost` is a drop, which the server lets rejoin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HuddleEndCause {
    /// The person left the huddle, or turned reading off.
    WindowClosed,
    /// The reader lost the huddle: Slack quit or crashed and came back without its window, or
    /// the Accessibility permission went away and the window did not show again.
    Lost,
}

impl HuddleEndCause {
    const fn window_closed() -> Self {
        Self::WindowClosed
    }
}

/// One thing the watcher saw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HuddleLine {
    /// The first line. `channel` is a channel name, or the other people's names in a DM.
    Started {
        schema: u32,
        seen_at: Timestamp,
        slack_version: String,
        layout_profile: String,
        window_title: String,
        channel: String,
        workspace: String,
    },
    Health {
        seen_at: Timestamp,
        state: HuddleHealth,
        reason: String,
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
    /// The user stopped recording the huddle. No row or overlay line is logged until
    /// `recording_resumed`.
    RecordingStopped {
        seen_at: Timestamp,
    },
    RecordingResumed {
        seen_at: Timestamp,
    },
    /// Sent every 60 s while the huddle is open, stopped too, so the server can tell a
    /// quiet huddle from one the reader lost.
    Heartbeat {
        seen_at: Timestamp,
    },
    /// The reader stopped following the huddle, for `cause`.
    Ended {
        seen_at: Timestamp,
        /// A line from a build before causes was a closed window.
        #[serde(default = "HuddleEndCause::window_closed")]
        cause: HuddleEndCause,
    },
}

impl HuddleLine {
    /// Whether the line carries the huddle's content: caption text, a participant's name or a
    /// title that names people. A Stop sends no such line; every other line still goes out.
    #[must_use]
    pub const fn is_content(&self) -> bool {
        match self {
            HuddleLine::Row { .. }
            | HuddleLine::Overlay { .. }
            | HuddleLine::Tile { .. }
            | HuddleLine::TileGone { .. }
            | HuddleLine::Started { .. } => true,
            HuddleLine::Health { .. }
            | HuddleLine::Language { .. }
            | HuddleLine::LayoutProfile { .. }
            | HuddleLine::CaptionsTabPressed { .. }
            | HuddleLine::RecordingStopped { .. }
            | HuddleLine::RecordingResumed { .. }
            | HuddleLine::Heartbeat { .. }
            | HuddleLine::Ended { .. } => false,
        }
    }

    #[must_use]
    pub fn seen_at(&self) -> Timestamp {
        match self {
            HuddleLine::Started { seen_at, .. }
            | HuddleLine::Health { seen_at, .. }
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

/// How well the watcher could read a huddle, worst last.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, strum::VariantArray,
)]
#[serde(rename_all = "kebab-case")]
pub enum HuddleHealth {
    /// Caption rows and tiles found by a layout profile tested on this Slack version.
    Healthy,
    /// A layout profile matched, but it was not tested on this Slack version.
    Untested,
    /// Only part was found: the overlay without the panel, the panel by structure alone, or no
    /// tiles.
    Degraded,
    /// The huddle window has no captions.
    CaptionsOff,
    /// No layout profile could read the huddle window.
    Broken,
}

impl HuddleHealth {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            HuddleHealth::Healthy => "healthy",
            HuddleHealth::Untested => "untested",
            HuddleHealth::Degraded => "degraded",
            HuddleHealth::CaptionsOff => "captions-off",
            HuddleHealth::Broken => "broken",
        }
    }

    /// Whether the note may miss lines or names, so the user should hear about it.
    #[must_use]
    pub fn is_warning(self) -> bool {
        match self {
            HuddleHealth::Healthy | HuddleHealth::Untested => false,
            HuddleHealth::Degraded | HuddleHealth::CaptionsOff | HuddleHealth::Broken => true,
        }
    }
}

/// Splits a huddle window title, `<channel> - <workspace> - Slack`, into channel and workspace.
/// The workspace is read from the right, since a channel or DM title can hold " - " too.
#[must_use]
pub fn split_window_title(title: &str) -> Option<(String, String)> {
    let rest = title.strip_suffix(" - Slack")?;
    let (channel, workspace) = rest.rsplit_once(" - ")?;
    let channel = channel.trim();
    let workspace = workspace.trim();
    (!channel.is_empty() && !workspace.is_empty())
        .then(|| (channel.to_owned(), workspace.to_owned()))
}
