//! The Slack huddle log: one JSON line per thing the huddle watcher saw in Slack's huddle window,
//! appended while the huddle runs. The log is the raw input; `parse` turns it into a transcript.


use jiff::Timestamp;
use serde::{Deserialize, Serialize};


/// The log format version, written on the `started` line.
pub const SCHEMA: u32 = 1;

/// One line of the huddle log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum LogLine {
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
    /// The huddle window closed.
    Ended {
        seen_at: Timestamp,
    },
}

impl LogLine {
    #[must_use]
    pub fn seen_at(&self) -> Timestamp {
        match self {
            LogLine::Started { seen_at, .. }
            | LogLine::Health { seen_at, .. }
            | LogLine::Tile { seen_at, .. }
            | LogLine::TileGone { seen_at, .. }
            | LogLine::Language { seen_at, .. }
            | LogLine::Row { seen_at, .. }
            | LogLine::Overlay { seen_at, .. }
            | LogLine::LayoutProfile { seen_at, .. }
            | LogLine::CaptionsTabPressed { seen_at }
            | LogLine::RecordingStopped { seen_at }
            | LogLine::RecordingResumed { seen_at }
            | LogLine::Ended { seen_at } => *seen_at,
        }
    }
}

/// How well the watcher could read a huddle, worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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



/// The log's file name: its start time, with no channel name, since a channel name can name a
/// client.
#[must_use]
pub fn log_file_name(started_at: Timestamp) -> String {
    // No colons: Windows rejects them in file names.
    format!(
        "{}-slack-huddle.jsonl",
        started_at.strftime("%Y%m%dT%H%M%S%.3fZ")
    )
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

