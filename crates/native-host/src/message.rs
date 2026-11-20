//! The messages on the port, in mc's shapes. The extension imports the generated TypeScript.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::video::{VideoFragmentFrame, VideoStateFrame};

/// The port protocol both sides must share. The host and the extension refuse a peer on another
/// version, because a frame one side sends (such as `stop_session`) is dropped as unknown by the
/// other. Bump it with any change to a frame's meaning or to the set of frames, or to what the
/// host relies on a tab to send. Version 3: the host reads liveness during a pause from the
/// tab's heartbeat, which an extension on version 2 does not send while paused. Version 4: the
/// host stores a paused `call_started` with no title, and the tab sends the title as `titled`
/// when capture records; a version 3 tab would leave the call untitled. Version 5 (decision 69):
/// the `video_fragment` and `video_state` frames, and `rejected` names its reason from the
/// closed set `RejectionReason` instead of free text.
pub const PROTOCOL_VERSION: u32 = 5;

/// A frame from the extension.
#[derive(Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ExtensionMessage {
    /// A liveness check. The host answers `pong`.
    Ping,
    Hello {
        protocol: u32,
        #[serde(default)]
        extension_version: Option<String>,
        /// The sessions the worker has open. Older extensions leave it out.
        #[serde(default)]
        #[ts(type = "Array<string> | undefined")]
        sessions: Vec<String>,
    },
    /// One call event. `seq` counts the session's events, so `<session_id>:<seq>` is unique.
    Event {
        seq: u64,
        session_id: String,
        /// An object with a `kind` such as `caption`, `chat` or `roster`. serde cannot hold a raw
        /// value inside a tagged enum, so the host stores it re-encoded, keys sorted.
        #[ts(type = "unknown")]
        event: serde_json::Value,
    },
    GetAppearance,
    /// The worker applied a `call_status` to its session and stored the result, or found the
    /// session already ended.
    CallStatusApplied {
        session_id: String,
        state: CallStatusState,
    },
    /// The worker stored a `stop_session`, or had already applied that request, or found the
    /// session ended. The host keeps the stop request until this arrives.
    StopApplied {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
    /// One fragment of the Meet tab's video. The host writes it into the call folder and sends
    /// no answer: a lost fragment costs two seconds of video.
    VideoFragment(VideoFragmentFrame),
    /// The tab capture of a session changed state.
    VideoState(VideoStateFrame),
}

impl ExtensionMessage {
    /// The `type` values this enum decodes. Any other type comes from a newer extension or is for
    /// the app, so the host skips it. ts-rs cannot read `#[serde(other)]`, so a catch-all
    /// variant is not possible here.
    pub const TYPES: [&'static str; 8] = [
        "ping",
        "hello",
        "event",
        "get_appearance",
        "call_status_applied",
        "stop_applied",
        "video_fragment",
        "video_state",
    ];
}

/// The desktop theme setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

/// A frame to the extension.
#[derive(Debug, Serialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum HostMessage {
    Pong,
    Welcome {
        protocol: u32,
        app_version: &'static str,
        open_sessions: Vec<String>,
    },
    /// The event is in the outbox on disk. The extension may drop it. `seq` counts one session, so
    /// the extension matches on `(session_id, seq)`.
    Ack {
        session_id: String,
        #[ts(type = "number")]
        seq: u64,
    },
    /// The host did not store the event, so the extension drops it instead of resending it.
    Rejected {
        session_id: String,
        #[ts(type = "number")]
        seq: u64,
        reason: RejectionReason,
    },
    Appearance {
        appearance: Appearance,
    },
    /// The user paused or resumed the Meet source in the desktop.
    CallStatus {
        session_id: String,
        state: CallStatusState,
    },
    /// The `hello` named another protocol version. The host ends the port after this frame, and
    /// the extension shows the state instead of retrying as if the app were missing.
    ProtocolMismatch {
        host_protocol: u32,
        app_version: &'static str,
    },
    /// The user pressed Stop on the call in the desktop. The extension applies its Stop for
    /// that session once per `request_id` and answers `stop_applied` each time, so a stop sent
    /// again by a new host after a closed port never stops a session the user resumed since.
    StopSession {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
}

/// Why the host refused an event. The worker acts on it: a `paused` refusal of a title asks
/// for a resend once Meet records again, and only `invalid` is a fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RejectionReason {
    /// Content captured while the user had Meet paused.
    Paused,
    /// Content captured after the user stopped the session in the desktop app.
    Stopped,
    /// An event that can never become an observation: its frame does not decode, or its session
    /// id cannot name one.
    Invalid,
}

/// The Meet switch in the desktop. `paused` stops the content of every Meet session while the
/// user has paused the Meet source: the tab sends no caption, chat or roster line, and keeps its
/// heartbeat. `recording` ends the pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CallStatusState {
    Paused,
    Recording,
}
