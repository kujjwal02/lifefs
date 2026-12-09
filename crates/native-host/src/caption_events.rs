//! The extension's caption telemetry: once a second in a Meet call, the tab's caption channel
//! counters, and the channel, press and captions control events since the last frame. The host
//! writes each event to its log. Nothing here is queued, acked or replayed.
//!
//! A Meet page can forge a frame, so an event reaches the log only under a name in `EVENT_NAMES`,
//! and each attribute only as a flag, a count or a code from a closed list. Page text has no way
//! in. `caption_counters` writes the counters.
//! Behaviour from meeting-capture `crates/app/src/meet_telemetry.rs:95-300,434-507` at 9ea7e3a.

use serde::Deserialize;
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::event::check_session_id;

/// The frame layout this host reads. The extension names its layout in each frame.
const SCHEMA: u32 = 2;

/// One second of a tab's caption telemetry.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct TelemetryFrame {
    pub schema: u32,
    pub session_id: String,
    /// When the tab posted it, RFC 3339.
    pub at: String,
    /// Each caption channel's counts since it opened.
    #[ts(type = "Array<Record<string, string | number | boolean>>")]
    pub channels: Vec<Value>,
    pub events: Vec<TelemetryEvent>,
}

/// One thing that happened to the tab's caption channels or captions control.
#[derive(Deserialize, TS)]
#[ts(export)]
pub struct TelemetryEvent {
    /// When it happened, RFC 3339.
    pub at: String,
    pub name: String,
    #[ts(type = "Record<string, string | number | boolean>")]
    pub attributes: Map<String, Value>,
}

/// Every event the extension sends. A new one is added here first.
const EVENT_NAMES: [&str; 10] = [
    "meet.caption.channel.opened",
    "meet.caption.channel.closed",
    "meet.caption.channel.error",
    "meet.caption.channel.close_blocked",
    "meet.caption.channels.opened",
    "meet.caption.channels.reopen",
    "meet.caption.press",
    "meet.caption.control.changed",
    "meet.caption.first_frame",
    "meet.caption.first_caption",
];

const CHANNEL_LABELS: &[&str] = &["captions", "captions_v2"];
/// `RTCErrorEvent.error.errorDetail` values in the WebRTC spec, and the extension's `unknown`.
const CHANNEL_ERROR_TYPES: &[&str] = &[
    "data-channel-failure",
    "dtls-failure",
    "fingerprint-failure",
    "sctp-failure",
    "sdp-syntax-error",
    "hardware-encoder-not-available",
    "hardware-encoder-error",
    "unknown",
];
const CONTROL_STATES: &[&str] = &["not_found", "unavailable", "on", "off"];
const CONTROL_STATES_BEFORE: &[&str] = &["none", "not_found", "unavailable", "on", "off"];
const CONTROL_KINDS: &[&str] = &["none", "button", "menu"];
/// The extension's codes for the English texts on Meet's captions control.
const CONTROL_TEXT_CODES: &[&str] = &[
    "none",
    "unknown",
    "turn_on_captions",
    "turn_off_captions",
    "captions_temporarily_unavailable",
    "captions_unavailable",
    "captions_and_translation",
];
const PRESS_KINDS: &[&str] = &["click", "shortcut"];
const PRESS_REASONS: &[&str] = &["first", "retry"];
const PRESS_ACTIVE_ELEMENTS: &[&str] = &[
    "none", "other", "body", "button", "div", "iframe", "input", "textarea",
];

/// A port serves one Chrome profile's calls, a handful at a time. Past this many the set starts
/// over, so a page that forges a new session id each second cannot grow it.
const MAX_OTHER_SCHEMA_SESSIONS: usize = 64;

/// Which sessions sent a frame in a layout this host does not read, so the warning comes once
/// per session and not once a second. A frame whose session id is invalid is warned once per
/// port: a broken or forged page sends one a second.
#[derive(Default)]
pub struct CaptionEventLog {
    other_schema_sessions: std::collections::HashSet<String>,
    invalid_session: InvalidSessionWarning,
}

/// Whether a frame's session and layout are ones this host reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameLayout {
    Read,
    Skipped,
}

#[derive(Default)]
enum InvalidSessionWarning {
    #[default]
    NotLogged,
    Logged,
}

impl CaptionEventLog {
    /// Writes the frame's events to the host log, and says whether the frame is one this host
    /// reads. A session id that could not name an observation is not one the worker sent, so its
    /// frame is skipped before the id is logged.
    pub(crate) fn take(&mut self, frame: &TelemetryFrame) -> FrameLayout {
        if check_session_id(&frame.session_id).is_err() {
            match self.invalid_session {
                InvalidSessionWarning::NotLogged => log_invalid_session(),
                InvalidSessionWarning::Logged => {}
            }
            self.invalid_session = InvalidSessionWarning::Logged;
            return FrameLayout::Skipped;
        }
        if frame.schema != SCHEMA {
            if self.other_schema_sessions.len() >= MAX_OTHER_SCHEMA_SESSIONS {
                self.other_schema_sessions.clear();
            }
            if self.other_schema_sessions.insert(frame.session_id.clone()) {
                log_other_schema();
            }
            return FrameLayout::Skipped;
        }
        for event in &frame.events {
            log_event(&frame.session_id, event);
        }
        FrameLayout::Read
    }
}

fn log_invalid_session() {
    tracing::warn!(
        error.kind = "native_host.telemetry_session_invalid",
        "skipped caption telemetry whose session id cannot name a session"
    );
}

fn log_other_schema() {
    tracing::warn!(
        error.kind = "native_host.telemetry_schema",
        "skipped caption telemetry in another layout; the extension and the app differ in version"
    );
}

/// The attribute as a code from `allowed`, or `None` when the page sent anything else.
fn code(
    attributes: &Map<String, Value>,
    key: &str,
    allowed: &[&'static str],
) -> Option<&'static str> {
    let sent = attributes.get(key)?.as_str()?;
    allowed.iter().copied().find(|code| *code == sent)
}

fn flag(attributes: &Map<String, Value>, key: &str) -> Option<bool> {
    attributes.get(key)?.as_bool()
}

fn count(attributes: &Map<String, Value>, key: &str) -> Option<u64> {
    attributes.get(key)?.as_u64()
}

fn log_event(session_id: &str, event: &TelemetryEvent) {
    let Some(name) = EVENT_NAMES.iter().copied().find(|name| *name == event.name) else {
        tracing::warn!(
            error.kind = "native_host.caption_event_unknown",
            "skipped a caption event whose name this host does not know"
        );
        return;
    };
    let sent = &event.attributes;
    tracing::info!(
        event.name = name,
        meet.session.id = session_id,
        error.type = code(sent, "error.type", CHANNEL_ERROR_TYPES),
        meet.caption.channel.label = code(sent, "meet.caption.channel.label", CHANNEL_LABELS),
        meet.caption.channel.id = count(sent, "meet.caption.channel.id"),
        meet.caption.channel.serial = count(sent, "meet.caption.channel.serial"),
        meet.caption.channel.is_own = flag(sent, "meet.caption.channel.is_own"),
        meet.caption.channel.negotiated = flag(sent, "meet.caption.channel.negotiated"),
        meet.caption.channel.ordered = flag(sent, "meet.caption.channel.ordered"),
        meet.caption.channel.max_retransmits = count(sent, "meet.caption.channel.max_retransmits"),
        meet.caption.channel.age_ms = count(sent, "meet.caption.channel.age_ms"),
        meet.caption.channel.lifetime_ms = count(sent, "meet.caption.channel.lifetime_ms"),
        meet.caption.channels.wait_ms = count(sent, "meet.caption.channels.wait_ms"),
        meet.caption.channels.is_meet_channel_seen =
            flag(sent, "meet.caption.channels.is_meet_channel_seen"),
        meet.caption.channels.reopen_number = count(sent, "meet.caption.channels.reopen_number"),
        meet.caption.control.state = code(sent, "meet.caption.control.state", CONTROL_STATES),
        meet.caption.control.state_before =
            code(sent, "meet.caption.control.state_before", CONTROL_STATES_BEFORE),
        meet.caption.control.kind = code(sent, "meet.caption.control.kind", CONTROL_KINDS),
        meet.caption.control.label = code(sent, "meet.caption.control.label", CONTROL_TEXT_CODES),
        meet.caption.control.notice = code(sent, "meet.caption.control.notice", CONTROL_TEXT_CODES),
        meet.caption.press.kind = code(sent, "meet.caption.press.kind", PRESS_KINDS),
        meet.caption.press.reason = code(sent, "meet.caption.press.reason", PRESS_REASONS),
        meet.caption.press.number = count(sent, "meet.caption.press.number"),
        meet.caption.press.has_focus = flag(sent, "meet.caption.press.has_focus"),
        meet.caption.press.is_visible = flag(sent, "meet.caption.press.is_visible"),
        meet.caption.press.is_key_default_prevented =
            flag(sent, "meet.caption.press.is_key_default_prevented"),
        meet.caption.press.active_element =
            code(sent, "meet.caption.press.active_element", PRESS_ACTIVE_ELEMENTS),
        "the Meet tab reported a caption event"
    );
}
