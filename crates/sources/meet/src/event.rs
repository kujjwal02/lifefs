//! The wire shape of one Meet observation body: the line the Meet extension sent, or the app
//! wrote for a call it ended. Unknown fields are ignored on purpose, so a newer extension still
//! parses.

use jiff::Timestamp;
use lifefs_core::SourceEndReason;
use serde::{Deserialize, Deserializer, Serialize};
use strum::VariantNames;
use ts_rs::TS;

/// One body of a call. The app's own lines, such as the end it writes for an idle call, have no
/// `seq`.
#[derive(Debug, Clone, Deserialize)]
pub struct MeetLine {
    pub seq: Option<u64>,
    pub received_at: Timestamp,
    pub event: CallEvent,
}

/// One call event, as the extension sent it. The wire form has a `kind` field; `read_lines`
/// nests the event under its kind first, because serde loses the field path inside a tagged
/// enum. Unknown fields are ignored, so a newer extension still parses.
///
/// `VARIANTS` lists the wire kinds `read_lines` knows; strum and serde both name them in snake
/// case. `unknown` is among them, and a body that claims that kind is unreadable.
#[derive(Debug, Clone, Serialize, Deserialize, TS, VariantNames)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[ts(export, tag = "kind", rename_all = "snake_case")]
pub enum CallEvent {
    CallStarted {
        #[ts(type = "string")]
        at: Timestamp,
        platform: CallPlatform,
        meeting_code: String,
        #[serde(default)]
        #[ts(optional = nullable)]
        title: Option<String>,
    },
    /// The call's title, which builds before decision 72 sent after a call that started while Meet
    /// was paused. No build sends it now; stored lines still read, so a rebuild keeps the title.
    #[ts(skip)]
    Titled { at: Timestamp, title: String },
    /// A caption with a higher `version` for the same `device_id` and `utterance_id` replaces
    /// the earlier text.
    Caption {
        #[ts(type = "string")]
        at: Timestamp,
        #[serde(deserialize_with = "id_text")]
        #[ts(type = "string")]
        device_id: String,
        #[serde(deserialize_with = "id_text")]
        #[ts(type = "string")]
        utterance_id: String,
        #[ts(type = "number")]
        version: u64,
        /// Empty when the device had no name yet. The parser then takes the roster's name.
        speaker: String,
        text: String,
        source: ReadSource,
    },
    Chat {
        #[ts(type = "string")]
        at: Timestamp,
        #[serde(deserialize_with = "id_text")]
        #[ts(type = "string")]
        message_id: String,
        /// Only channel chat carries the sender's device.
        #[serde(default)]
        #[ts(optional)]
        device_id: Option<String>,
        /// Empty when the device had no name yet, as for a caption's `speaker`.
        sender: String,
        text: String,
        source: ReadSource,
    },
    /// The whole participant list, each time it changes.
    Roster {
        #[ts(type = "string")]
        at: Timestamp,
        participants: Vec<RosterParticipant>,
    },
    Health {
        #[ts(type = "string")]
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
        #[ts(type = "number")]
        parse_failures: u64,
        #[serde(default)]
        #[ts(optional = nullable)]
        detail: Option<String>,
    },
    /// The tab is in the call and recording. The extension sends one a minute, so a silent
    /// meeting does not read as a call the browser left.
    Heartbeat {
        #[ts(type = "string")]
        at: Timestamp,
    },
    /// The user stopped recording the call, in the popup or the desktop app. Captions and chat
    /// are not stored until `recording_resumed`.
    RecordingStopped {
        #[ts(type = "string")]
        at: Timestamp,
    },
    /// The user resumed recording the call.
    RecordingResumed {
        #[ts(type = "string")]
        at: Timestamp,
    },
    CallEnded {
        #[ts(type = "string")]
        at: Timestamp,
        reason: EndReason,
    },
    /// A kind this app does not know, from a newer extension.
    #[ts(skip)]
    Unknown,
}

impl CallEvent {
    /// When the event happened in the call. `None` for an unknown kind.
    #[must_use]
    pub fn at(&self) -> Option<Timestamp> {
        match self {
            CallEvent::CallStarted { at, .. }
            | CallEvent::Titled { at, .. }
            | CallEvent::Caption { at, .. }
            | CallEvent::Chat { at, .. }
            | CallEvent::Roster { at, .. }
            | CallEvent::Health { at, .. }
            | CallEvent::Heartbeat { at }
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
            | CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CallPlatform {
    Meet,
}

/// Where the extension read a caption or a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ReadSource {
    /// Meet's data channels.
    Channel,
    /// The page's captions and chat panels.
    Dom,
}

/// Where captions come from right now, or `None` when the extension reads none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EndReason {
    Left,
    TabClosed,
    Kicked,
    PageUnload,
    /// The user pressed Stop, then Resume after the 5 minute resume window.
    Stopped,
    /// Written by meeting-capture's app: no extension port had the call open for 5 minutes.
    /// lifefs never writes it; its server decides idle ends itself.
    Idle,
    /// Written by meeting-capture's app: it found the call open at start. lifefs never writes
    /// it.
    AppRestarted,
}

/// What a `call_ended` line means for the call. The server's call lifecycle and the host's
/// rejoin check both read ends through this one mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetEnd {
    /// The tab saw the call end.
    Source(SourceEndReason),
    /// The popup Stop, not resumed within 5 min: the same end as the tray's Stop.
    UserStopped,
    /// `idle` or `app_restarted`, which only meeting-capture's app wrote. lifefs never writes
    /// them; its server decides those ends itself, so the line moves nothing.
    LeftToServer,
}

impl EndReason {
    #[must_use]
    pub const fn end(self) -> MeetEnd {
        match self {
            Self::Left => MeetEnd::Source(SourceEndReason::Left),
            Self::TabClosed => MeetEnd::Source(SourceEndReason::TabClosed),
            Self::Kicked => MeetEnd::Source(SourceEndReason::Kicked),
            Self::PageUnload => MeetEnd::Source(SourceEndReason::PageUnload),
            Self::Stopped => MeetEnd::UserStopped,
            Self::Idle | Self::AppRestarted => MeetEnd::LeftToServer,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RosterParticipant {
    #[serde(deserialize_with = "id_text")]
    #[ts(type = "string")]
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
