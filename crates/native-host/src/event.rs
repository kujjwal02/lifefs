use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::PendingUpload;
use lifefs_source_meet::{CallEvent, read_lines};

const MAX_SESSION_ID_CHARS: usize = 128;

/// An event that can never become an observation: its session id cannot form the
/// observation's external id.
#[derive(Debug, thiserror::Error)]
#[error("session_id {0}")]
pub struct InvalidEvent(&'static str);

/// What the host's Meet parser read in an event.
pub enum EventReading {
    Read(CallEvent),
    /// The parser could not read it, as for a known kind whose fields a newer extension
    /// changed. The host still stores it: the server's parser classifies each body, and a body
    /// it cannot read moves no call but stays as an observation.
    Unreadable,
}

/// Whether an event carries the meeting's content, for the user's Stop: content captured after
/// a Stop is refused, and the call's start, end, heartbeats and health still pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventContent {
    /// The call's start, end, heartbeats and health, and the user's own Stop and Resume.
    NoContent,
    /// A caption, chat or roster line.
    Content,
    /// A kind the host cannot read may carry content.
    Unread,
}

/// One event from the tab, as the host's Meet parser reads it, with the observation that
/// stores it.
pub struct DecodedEvent {
    pub reading: EventReading,
    /// The observation with the body as the tab sent it.
    pub upload: PendingUpload,
    /// The tab's `kind` is `call_started`, read or not.
    is_call_start: bool,
    received_at: Timestamp,
}

impl DecodedEvent {
    /// Whether the event carries content.
    pub const fn content(&self) -> EventContent {
        content_of(&self.reading)
    }

    /// When the call started, for a `call_started` event. The pause check and tab video read
    /// it. A `call_started` the parser cannot read counts from its arrival, so it is still judged.
    pub fn call_start_at(&self) -> Option<Timestamp> {
        if !self.is_call_start {
            return None;
        }
        Some(match &self.reading {
            EventReading::Read(event) => event.at().unwrap_or(self.received_at),
            EventReading::Unreadable => self.received_at,
        })
    }

    /// The meeting code a `call_started` names, when the parser read one. An empty code names
    /// no meeting.
    pub fn meeting_code(&self) -> Option<&str> {
        match &self.reading {
            EventReading::Read(CallEvent::CallStarted { meeting_code, .. }) => {
                Some(meeting_code.as_str()).filter(|code| !code.is_empty())
            }
            EventReading::Read(
                CallEvent::CallEnded { .. }
                | CallEvent::Titled { .. }
                | CallEvent::Caption { .. }
                | CallEvent::Chat { .. }
                | CallEvent::Roster { .. }
                | CallEvent::Health { .. }
                | CallEvent::Heartbeat { .. }
                | CallEvent::RecordingStopped { .. }
                | CallEvent::RecordingResumed { .. }
                | CallEvent::Unknown,
            )
            | EventReading::Unreadable => None,
        }
    }

    /// When the tab captured the event, if the parser read a time from it.
    pub fn captured_at(&self) -> Option<Timestamp> {
        match &self.reading {
            EventReading::Read(event) => event.at(),
            EventReading::Unreadable => None,
        }
    }
}

/// Whether an event carries content. This is the one place that says which kinds do.
const fn content_of(reading: &EventReading) -> EventContent {
    let EventReading::Read(event) = reading else {
        return EventContent::Unread;
    };
    match event {
        CallEvent::CallStarted { .. }
        | CallEvent::CallEnded { .. }
        | CallEvent::Heartbeat { .. }
        | CallEvent::Health { .. }
        | CallEvent::RecordingStopped { .. }
        | CallEvent::RecordingResumed { .. } => EventContent::NoContent,
        CallEvent::Titled { .. }
        | CallEvent::Caption { .. }
        | CallEvent::Chat { .. }
        | CallEvent::Roster { .. } => EventContent::Content,
        CallEvent::Unknown => EventContent::Unread,
    }
}

fn reading_of(body: &str) -> EventReading {
    match read_lines(&[body.as_bytes()]).map(|lines| lines.into_iter().next()) {
        Ok(Some(line)) => EventReading::Read(line.event),
        Ok(None) | Err(_) => EventReading::Unreadable,
    }
}

/// Whether a stored Meet row's body carries content, by the gate's rule: a kind the host cannot
/// read counts as content. The desktop's Stop and Resume writes drop such rows from their stretch.
#[must_use]
pub fn carries_content(body: &str) -> bool {
    match content_of(&reading_of(body)) {
        EventContent::NoContent => false,
        EventContent::Content | EventContent::Unread => true,
    }
}

fn body_text(seq: u64, received_at: Timestamp, event: impl std::fmt::Display) -> String {
    format!(r#"{{"seq":{seq},"received_at":"{received_at}","event":{event}}}"#)
}

/// Decodes one event. Its body is mc's log line, which the Meet parser reads: `seq`, `received_at`
/// and the event. The host reads it with the same parser, for its pause check, its Stop rule and
/// the line's time. A body the parser cannot read is stored as it came: the host must not drop a
/// line a newer extension wrote.
///
/// # Errors
///
/// Returns `InvalidEvent` for a session id that cannot name an observation.
pub fn decode_event(
    session_id: &str,
    seq: u64,
    event: &serde_json::Value,
    received_at: Timestamp,
) -> Result<DecodedEvent, InvalidEvent> {
    check_session_id(session_id)?;
    let body = body_text(seq, received_at, event);
    let reading = reading_of(&body);
    let observed_at = match &reading {
        EventReading::Read(event) => event.at().unwrap_or(received_at),
        EventReading::Unreadable => received_at,
    };
    Ok(DecodedEvent {
        upload: PendingUpload {
            source: SourceKind::Meet,
            external_id: format!("{session_id}:{seq}"),
            stream_key: session_id.to_owned(),
            observed_at,
            body,
        },
        reading,
        is_call_start: event.get("kind").and_then(serde_json::Value::as_str)
            == Some("call_started"),
        received_at,
    })
}

pub(crate) fn check_session_id(session_id: &str) -> Result<(), InvalidEvent> {
    if session_id.is_empty() {
        return Err(InvalidEvent("is empty"));
    }
    if session_id.chars().count() > MAX_SESSION_ID_CHARS {
        return Err(InvalidEvent("is over 128 characters"));
    }
    if session_id
        .chars()
        .any(|c| c == ':' || c.is_control() || c.is_whitespace())
    {
        return Err(InvalidEvent("has a colon, space or control character"));
    }
    Ok(())
}
