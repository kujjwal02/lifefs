//! The wire shape of one Meet observation body: the line the Meet extension sent, or the app
//! wrote for a call it ended. Unknown fields are ignored on purpose, so a newer extension still
//! parses.

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};

/// One body of a call. The app's own lines, such as the end it writes for an idle call, have no
/// `seq`.
#[derive(Debug, Clone, Deserialize)]
pub struct MeetLine {
    pub seq: Option<u64>,
    pub received_at: Timestamp,
    pub event: CallEvent,
}

/// One call event, as the extension sent it. The wire form has a `kind` field; `read_lines`
/// nests the event under its kind first, because serde loses the field path inside a tagged enum. Unknown fields are ignored, so a newer extension
/// still parses.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallEvent {
    CallStarted {
        at: Timestamp,
        platform: CallPlatform,
        meeting_code: String,
        #[serde(default)]
        title: Option<String>,
    },
    /// A caption with a higher `version` for the same `device_id` and `utterance_id` replaces
    /// the earlier text.
    Caption {
        at: Timestamp,
        #[serde(deserialize_with = "id_text")]
        device_id: String,
        #[serde(deserialize_with = "id_text")]
        utterance_id: String,
        version: u64,
        /// Empty when the device had no name yet. The parser then takes the roster's name.
        speaker: String,
        text: String,
        source: ReadSource,
    },
    Chat {
        at: Timestamp,
        #[serde(deserialize_with = "id_text")]
        message_id: String,
        /// Only channel chat carries the sender's device.
        #[serde(default)]
        device_id: Option<String>,
        /// Empty when the device had no name yet, as for a caption's `speaker`.
        sender: String,
        text: String,
        source: ReadSource,
    },
    /// The whole participant list, each time it changes.
    Roster {
        at: Timestamp,
        participants: Vec<RosterParticipant>,
    },
    Health {
        at: Timestamp,
        source: HealthSource,
        /// Meet's captions button is on, and Meet does not refuse captions.
        captions_on: bool,
        /// Meet's caption box is on screen. The button can read on with no box, while the
        /// captions go to Meet extension's channels. Older extensions leave it out.
        #[serde(default)]
        caption_box_shown: bool,
        /// Meet refuses captions: its captions button is disabled, or says live captions are
        /// unavailable. Older extensions leave it out.
        #[serde(default)]
        captions_unavailable: bool,
        /// Frames on a caption channel fail to decode in a row, with no channel caption since.
        #[serde(default)]
        caption_frames_failing: bool,
        parse_failures: u64,
        #[serde(default)]
        detail: Option<String>,
    },
    /// Written by the app: the user stopped recording the call. Captions and chat are not
    /// stored until `recording_resumed`.
    RecordingStopped {
        at: Timestamp,
    },
    /// Written by the app: the user resumed recording the call.
    RecordingResumed {
        at: Timestamp,
    },
    CallEnded {
        at: Timestamp,
        reason: EndReason,
    },
    /// A kind this app does not know, from a newer extension.
    Unknown,
}

impl CallEvent {
    /// When the event happened in the call. `None` for an unknown kind.
    #[must_use]
    pub fn at(&self) -> Option<Timestamp> {
        match self {
            CallEvent::CallStarted { at, .. }
            | CallEvent::Caption { at, .. }
            | CallEvent::Chat { at, .. }
            | CallEvent::Roster { at, .. }
            | CallEvent::Health { at, .. }
            | CallEvent::RecordingStopped { at }
            | CallEvent::RecordingResumed { at }
            | CallEvent::CallEnded { at, .. } => Some(*at),
            CallEvent::Unknown => None,
        }
    }

    /// Why the call ended, for an event that ends its call.
    #[must_use]
    pub fn end_reason(&self) -> Option<EndReason> {
        match self {
            CallEvent::CallEnded { reason, .. } => Some(*reason),
            CallEvent::CallStarted { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::Unknown => None,
        }
    }

    /// Whether the event ends its call.
    #[must_use]
    pub fn ends_call(&self) -> bool {
        self.end_reason().is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallPlatform {
    Meet,
}

/// Where the extension read a caption or a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadSource {
    /// Meet's data channels.
    Channel,
    /// The page's captions and chat panels.
    Dom,
}

/// Where captions come from right now, or `None` when the extension reads none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthSource {
    Channel,
    Dom,
    None,
}

impl HealthSource {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Channel => "channel",
            Self::Dom => "dom",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Left,
    TabClosed,
    Kicked,
    PageUnload,
    /// Written by the app: no extension port had the call open for 5 minutes.
    Idle,
    /// Written by the app: it found the call open at start, after a quit or a crash.
    AppRestarted,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RosterParticipant {
    #[serde(deserialize_with = "id_text")]
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub is_self: bool,
}

// The DOM reader numbers utterances, and the data channels use strings, so an id may be either.
fn id_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IdText {
        Text(String),
        Number(u64),
    }
    Ok(match IdText::deserialize(deserializer)? {
        IdText::Text(text) => text,
        IdText::Number(number) => number.to_string(),
    })
}
