use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::PendingUpload;
use lifefs_source_meet::{CallEvent, ParseError, read_lines};

const MAX_SESSION_ID_CHARS: usize = 128;

/// An event that can never become an observation.
#[derive(Debug, thiserror::Error)]
pub enum InvalidEvent {
    #[error("session_id {0}")]
    SessionId(&'static str),
    #[error("the event is not a Meet call event: {0}")]
    Shape(ParseError),
}

/// One event from the tab, decoded as the Meet call event the server will parse, with the
/// observation that stores it.
pub struct DecodedEvent {
    pub event: CallEvent,
    pub upload: PendingUpload,
}

impl DecodedEvent {
    /// Whether the event may be stored while the user has paused Meet. Only `call_started`
    /// passes: it carries no speech and gives the call its title and Meet code. Every other
    /// kind, including a kind a newer extension adds, waits for Resume.
    pub fn passes_pause(&self) -> bool {
        match self.event {
            CallEvent::CallStarted { .. } => true,
            CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => false,
        }
    }
}

/// Decodes one event. Its body is mc's log line, which the Meet parser reads: `seq`,
/// `received_at` and the event. The host reads it with the same parser, so an event the server
/// could not parse is refused here, before the tab drops its copy.
///
/// # Errors
///
/// Returns `InvalidEvent` for a session id or event that cannot be stored.
pub fn decode_event(
    session_id: &str,
    seq: u64,
    event: &serde_json::Value,
    received_at: Timestamp,
) -> Result<DecodedEvent, InvalidEvent> {
    check_session_id(session_id)?;
    let body = format!(r#"{{"seq":{seq},"received_at":"{received_at}","event":{event}}}"#);
    let line = read_lines(&[body.as_bytes()])
        .map_err(InvalidEvent::Shape)?
        .into_iter()
        .next()
        .ok_or(InvalidEvent::Shape(ParseError::NoEvents))?;
    Ok(DecodedEvent {
        upload: PendingUpload {
            source: SourceKind::Meet,
            external_id: format!("{session_id}:{seq}"),
            stream_key: session_id.to_owned(),
            observed_at: line.event.at().unwrap_or(received_at),
            body,
        },
        event: line.event,
    })
}

fn check_session_id(session_id: &str) -> Result<(), InvalidEvent> {
    if session_id.is_empty() {
        return Err(InvalidEvent::SessionId("is empty"));
    }
    if session_id.chars().count() > MAX_SESSION_ID_CHARS {
        return Err(InvalidEvent::SessionId("is over 128 characters"));
    }
    if session_id
        .chars()
        .any(|c| c == ':' || c.is_control() || c.is_whitespace())
    {
        return Err(InvalidEvent::SessionId(
            "has a colon, space or control character",
        ));
    }
    Ok(())
}
