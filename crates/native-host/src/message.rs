//! The messages on the port, in mc's shapes. The extension imports the generated TypeScript.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The extension's request for the desktop theme.
pub const PROTOCOL_VERSION: u32 = 1;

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
    /// session already ended. The host keeps a stop request until this arrives.
    CallStatusApplied {
        session_id: String,
        state: CallStatusState,
    },
}

impl ExtensionMessage {
    /// The `type` values this enum decodes. Any other type comes from a newer extension or is for
    /// the app, so the host skips it. ts-rs cannot read `#[serde(other)]`, so a catch-all
    /// variant is not possible here.
    pub const TYPES: [&'static str; 5] = [
        "ping",
        "hello",
        "event",
        "get_appearance",
        "call_status_applied",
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
    /// The event can never be stored, so the extension drops it instead of resending it.
    Rejected {
        session_id: String,
        #[ts(type = "number")]
        seq: u64,
        reason: String,
    },
    Appearance {
        appearance: Appearance,
    },
    /// The user changed the call from the desktop. The extension maps `stopped` to its Stop for
    /// that session.
    CallStatus {
        session_id: String,
        state: CallStatusState,
    },
}

/// What the desktop says about a session's capture. `paused` holds every Meet session while the
/// user has paused the Meet source; `recording` ends that hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CallStatusState {
    Stopped,
    Paused,
    Recording,
}
