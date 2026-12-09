//! The messages on the port, in mc's shapes. The extension imports the generated TypeScript.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::call_status::MeetCallStatus;
use crate::caption_events::TelemetryFrame;
use crate::settings::MeetSettings;
use crate::video::{VideoFragmentFrame, VideoStateFrame};

/// The port protocol both sides must share. The host and the extension refuse a peer on another
/// version, because a frame one side sends (such as `stop_session`) is dropped as unknown by the
/// other. Bump it with any change to a frame's meaning or to the set of frames, or to what the
/// host relies on a tab to send. Version 5 (decision 69): the `video_fragment` and `video_state`
/// frames, and `rejected` names its reason from the closed set `RejectionReason` instead of free
/// text. Version 6 (decision 72): the host judges a session once, at its `call_started`, and
/// refuses every event of a declined session with `declined`; `call_status` and `titled` are
/// gone. Version 7: a session whose `call_started` never reached the host is refused with
/// `unjudged`, not `declined`. Version 8: the host sends `settings` and fills `welcome`'s
/// `settings` and `folder_version`, and logs the tab's `telemetry` frames. Version 9
/// (decision 118): the menu's Resume, as `resume_session` and its answer `resume_applied`.
/// Version 10 (decision 127): `settings` carries `time_zone`, the zone the popup shows times in.
/// Version 11 (decisions 69 and 113): the extension sends `pages_away`, and the host sends
/// `call_status`, which the popup and the toolbar icon show and which carries the call's video
/// wish; while a call wants video, the host repeats it every 5 s and the extension stops tab
/// video after 10 s without one. Version 12 (decision 69): `call_status` always carries
/// `reason_text`.
pub const PROTOCOL_VERSION: u32 = 12;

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
        /// The browser's name as the extension sends it, for the app's Settings. Older
        /// extensions leave it out. It stays text here so a name this host lacks never fails the
        /// hello; `note_hello` maps it to an `ExtensionBrowser`.
        #[serde(default)]
        #[ts(optional)]
        browser: Option<String>,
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
    /// The worker stored a `stop_session`, or had already applied that request, or found the
    /// session ended. The host keeps the stop request until this arrives.
    StopApplied {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
    /// The worker stored a `resume_session`, or had already applied that request, or found the
    /// session ended or not stopped. The host relays the Resume until this arrives.
    ResumeApplied {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
    /// One fragment of the Meet tab's video. The host writes it into the call folder and sends
    /// no answer: a lost fragment costs two seconds of video.
    VideoFragment(VideoFragmentFrame),
    /// The tab capture of a session changed state.
    VideoState(VideoStateFrame),
    /// One second of a tab's caption channel counters and events. The host logs the events,
    /// writes the counters as a metric row in the call's dump folder, and sends no answer: a lost
    /// second costs nothing.
    Telemetry(TelemetryFrame),
    /// The sessions whose tab left or reloaded and has not come back. The host logs it, so a tab
    /// that is gone for a moment is not taken for a call that stopped recording.
    PagesAway {
        session_ids: Vec<String>,
    },
}

impl ExtensionMessage {
    /// The `type` values this enum decodes. Any other type comes from a newer extension, or is
    /// debug material this Mac has no store for (`telemetry_frames`, `frame_failed`,
    /// `page_snapshot`), so the host skips it. ts-rs cannot read `#[serde(other)]`, so a catch-all
    /// variant is not possible here.
    pub const TYPES: [&'static str; 10] = [
        "ping",
        "hello",
        "event",
        "get_appearance",
        "stop_applied",
        "resume_applied",
        "video_fragment",
        "video_state",
        "telemetry",
        "pages_away",
    ];
}

/// The Chromium browser the extension runs in, from its user agent brands. A brand this list
/// lacks, such as Arc or Vivaldi, is `chromium`, whether the extension or this host maps it.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    TS,
    strum::IntoStaticStr,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[ts(export)]
pub enum ExtensionBrowser {
    Chrome,
    Edge,
    Brave,
    Chromium,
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
        /// The version of the extension folder on disk. The extension reloads itself, once per
        /// version and with no call open, when it runs another. `None` when the data folder
        /// holds no extension.
        folder_version: Option<String>,
        open_sessions: Vec<String>,
        settings: MeetSettings,
    },
    /// The desktop settings the extension acts on changed while the port was open.
    Settings {
        settings: MeetSettings,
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
    /// The `hello` named another protocol version. The host ends the port after this frame, and
    /// the extension shows the state instead of retrying as if the app were missing. A peer on
    /// any version reads this frame, so it only gains fields. `folder_version` is as in
    /// `welcome`: an extension older than the folder the app copied reloads itself into it, so an
    /// app update that bumps the protocol needs no hand reload in Chrome.
    ProtocolMismatch {
        host_protocol: u32,
        app_version: &'static str,
        folder_version: Option<String>,
    },
    /// The user pressed Stop on the call in the desktop. The extension applies its Stop for
    /// that session once per `request_id` and answers `stop_applied` each time, so a stop sent
    /// again by a new host after a closed port never stops a session the user resumed since.
    StopSession {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
    /// The user pressed Resume on a call the desktop stopped. The extension applies the popup's
    /// Resume rules for that session once per `request_id` and answers `resume_applied`. The host
    /// sends it only while no newer `stop_session` of the session waits.
    ResumeSession {
        session_id: String,
        #[ts(type = "number")]
        request_id: i64,
    },
    /// The open Meet calls as the desktop sees them. It replaces the last one. The host sends it
    /// when it changes and, while a call wants its tab video, every 5 s.
    CallStatus {
        calls: Vec<MeetCallStatus>,
    },
}

/// Why the host refused an event. The worker acts on it: `declined` and `unjudged` mark the
/// session as not recorded for its whole life, and only `invalid` is a fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RejectionReason {
    /// The session's call started while the user had Meet paused (decision 72). The host
    /// stores none of its events.
    Declined,
    /// The session's `call_started` never reached the host (the tab dropped it from a full
    /// queue), so the host cannot judge its start against the pause, or the start or its
    /// judgement is older than the kept span (7 days). The host stores none of its events.
    Unjudged,
    /// Content captured after the user stopped the session in the desktop app.
    Stopped,
    /// An event that can never become an observation: its frame does not decode, or its session
    /// id cannot name one.
    Invalid,
}
