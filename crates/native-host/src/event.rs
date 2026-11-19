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

/// What a paused Meet does with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhilePaused {
    /// `call_started` and `call_ended`: they carry no speech. The start gives the call its title
    /// and Meet code. The end must reach the server, or a meeting that ends during the pause
    /// stays open and the next meeting with the same Meet code joins it.
    Stored,
    /// A caption, chat or roster line: the meeting's content, which a pause must not record.
    /// A tab that sends one after it confirmed the pause was resumed in its popup.
    RefusedSpeech,
    /// Any other line waits for Resume too, but says nothing about the tab's own state.
    RefusedSignal,
}

/// One event from the tab, as the host's Meet parser reads it, with the observation that
/// stores it.
pub struct DecodedEvent {
    pub reading: EventReading,
    pub upload: PendingUpload,
}

impl DecodedEvent {
    /// What a pause of Meet does with the event. An event the parser cannot read may carry
    /// speech, so it waits for Resume.
    pub const fn while_paused(&self) -> WhilePaused {
        let EventReading::Read(event) = &self.reading else {
            return WhilePaused::RefusedSignal;
        };
        match event {
            CallEvent::CallStarted { .. } | CallEvent::CallEnded { .. } => WhilePaused::Stored,
            CallEvent::Caption { .. } | CallEvent::Chat { .. } | CallEvent::Roster { .. } => {
                WhilePaused::RefusedSpeech
            }
            CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::Unknown => WhilePaused::RefusedSignal,
        }
    }
}

/// Decodes one event. Its body is mc's log line, which the Meet parser reads: `seq`,
/// `received_at` and the event. The host reads it with the same parser, for its pause rule
/// and the line's time. A body the parser cannot read is stored as it came: the host must not
/// drop a line a newer extension wrote.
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
    let body = format!(r#"{{"seq":{seq},"received_at":"{received_at}","event":{event}}}"#);
    let reading = match read_lines(&[body.as_bytes()]).map(|lines| lines.into_iter().next()) {
        Ok(Some(line)) => EventReading::Read(line.event),
        Ok(None) | Err(_) => EventReading::Unreadable,
    };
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
    })
}

fn check_session_id(session_id: &str) -> Result<(), InvalidEvent> {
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
