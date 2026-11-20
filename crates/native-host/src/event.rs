use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::{PendingUpload, SwitchLog};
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

/// What a pause of Meet does with an event (decision 54). A pause stops the meeting's content,
/// not the call's life: lines with no content still reach the server, so it keeps a paused call
/// open on its heartbeats and ends it at its real end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhilePaused {
    /// A line with no content: the call's start, end, heartbeats and health, and the user's own
    /// Stop and Resume. The start gives the call its Meet code, and its title only when Meet is not paused.
    Stored,
    /// A caption, chat or roster line: the meeting's content, which a pause must not record.
    /// A tab that sends one after it confirmed the pause was resumed in its popup.
    RefusedContent,
    /// A kind the host cannot read may carry content, so it is refused too. It says nothing
    /// about the tab's own state.
    RefusedUnread,
}

/// One event from the tab, as the host's Meet parser reads it, with the observation that
/// stores it.
pub struct DecodedEvent {
    pub reading: EventReading,
    /// The observation with the body as the tab sent it.
    pub upload: PendingUpload,
    seq: u64,
    received_at: Timestamp,
}

impl DecodedEvent {
    /// What a pause of Meet does with the event. This is the one place that says which kinds
    /// pass a pause.
    pub const fn while_paused(&self) -> WhilePaused {
        let EventReading::Read(event) = &self.reading else {
            return WhilePaused::RefusedUnread;
        };
        match event {
            CallEvent::CallStarted { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::Health { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. } => WhilePaused::Stored,
            // A title names people, so it is content (decision 54).
            CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. } => WhilePaused::RefusedContent,
            CallEvent::Unknown => WhilePaused::RefusedUnread,
        }
    }
}

impl DecodedEvent {
    /// When the call started, for a `call_started` event. Tab video takes only a call folder the
    /// supervisor made from then on.
    pub fn call_started_at(&self) -> Option<Timestamp> {
        match &self.reading {
            EventReading::Read(event @ CallEvent::CallStarted { .. }) => event.at(),
            EventReading::Read(_) | EventReading::Unreadable => None,
        }
    }

    /// When the tab captured the event, if the parser read a time from it.
    pub fn captured_at(&self) -> Option<Timestamp> {
        match &self.reading {
            EventReading::Read(event) => event.at(),
            EventReading::Unreadable => None,
        }
    }

    /// Whether Meet was paused when the tab captured the event. A line can reach the host long
    /// after its capture (a tab or worker queue across a host outage), so the pause at arrival
    /// says nothing about it. A line with no capture time is judged by the pause now.
    pub fn was_captured_while_paused(&self, switches: &SwitchLog) -> bool {
        self.captured_at().map_or_else(
            || switches.is_paused(SourceKind::Meet),
            |at| switches.is_paused_at(SourceKind::Meet, at),
        )
    }
}

impl DecodedEvent {
    /// The observation to store while Meet is paused: the body rebuilt from the fields this build
    /// knows, not the tab's raw body. The Meet wire type ignores unknown fields, so a newer
    /// extension that adds a content field to a kind with no content (`heartbeat`, `health`)
    /// would pass the pause gate by its kind alone. `None` for an event the parser did not read.
    pub fn into_known_fields_upload(self) -> Option<PendingUpload> {
        let EventReading::Read(event) = &self.reading else {
            return None;
        };
        // The calendar title of a call names people, so the stored start line has none. The tab
        // sends it as `titled` when capture records.
        let known = match event {
            CallEvent::CallStarted {
                at,
                platform,
                meeting_code,
                ..
            } => CallEvent::CallStarted {
                at: *at,
                platform: *platform,
                meeting_code: meeting_code.clone(),
                title: None,
            }
            .to_wire_value()?,
            CallEvent::Titled { .. }
            | CallEvent::Caption { .. }
            | CallEvent::Chat { .. }
            | CallEvent::Roster { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => event.to_wire_value()?,
        };
        Some(PendingUpload {
            body: body_text(self.seq, self.received_at, &known),
            ..self.upload
        })
    }
}

fn body_text(seq: u64, received_at: Timestamp, event: impl std::fmt::Display) -> String {
    format!(r#"{{"seq":{seq},"received_at":"{received_at}","event":{event}}}"#)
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
    let body = body_text(seq, received_at, event);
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
        seq,
        received_at,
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
