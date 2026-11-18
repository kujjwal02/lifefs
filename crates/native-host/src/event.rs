use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::PendingUpload;
use serde::Deserialize;

const MAX_SESSION_ID_CHARS: usize = 128;

/// An event that can never become an observation.
#[derive(Debug, thiserror::Error)]
pub enum InvalidEvent {
    #[error("session_id {0}")]
    SessionId(&'static str),
    #[error("event is not a JSON object with a text kind: {0}")]
    Shape(serde_json::Error),
}

#[derive(Deserialize)]
struct EventHeader {
    // Read only to prove the object has one. Unknown kinds still queue: a gap in `seq` would
    // look like a lost line.
    #[allow(dead_code)]
    kind: String,
    #[serde(default)]
    at: Option<Timestamp>,
}

/// The observation for one event. Its body is mc's log line, which the Meet parser reads:
/// `seq`, `received_at` and the event.
///
/// # Errors
///
/// Returns `InvalidEvent` for a session id or event that cannot be stored.
pub fn observation_of(
    session_id: &str,
    seq: u64,
    event: &serde_json::Value,
    received_at: Timestamp,
) -> Result<PendingUpload, InvalidEvent> {
    check_session_id(session_id)?;
    let header = EventHeader::deserialize(event).map_err(InvalidEvent::Shape)?;
    let body = format!(r#"{{"seq":{seq},"received_at":"{received_at}","event":{event}}}"#);
    Ok(PendingUpload {
        source: SourceKind::Meet,
        external_id: format!("{session_id}:{seq}"),
        stream_key: session_id.to_owned(),
        observed_at: header.at.unwrap_or(received_at),
        body,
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
