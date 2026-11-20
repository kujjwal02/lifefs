use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::{Outbox, OutboxError, StopRequest};

use crate::event::decode_event;
use crate::frames::{FrameFlow, read_frame, write_frame};
use crate::gate::{Admission, Refusal, admit};
use crate::message::{CallStatusState, ExtensionMessage, HostMessage, PROTOCOL_VERSION};
use crate::settings::read_appearance;
use crate::video::TabVideos;

/// How often the host looks for stop requests and pause changes the desktop wrote. A timer sets
/// it, not an idle port: a tab in a busy call sends frames faster than once a second.
const STOP_POLL: Duration = Duration::from_secs(1);

#[derive(serde::Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
}

/// Why the host stopped. Chrome then closes the port and the extension reconnects and resends
/// every event it holds unacked.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("port I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("the outbox refused a commit: {0}")]
    Outbox(#[from] OutboxError),
    #[error("a frame is not a JSON object with a type: {0}")]
    Decode(#[source] serde_json::Error),
    #[error("cannot encode a reply: {0}")]
    Encode(#[source] serde_json::Error),
}

/// What the host knows of the port between frames.
struct Port {
    is_welcomed: bool,
    /// Sessions this host saw in `hello` or in an event. A second Chrome profile runs a second
    /// host on the same outbox, and it must not take this host's stop requests.
    held_sessions: Vec<String>,
    /// What each held session was last told about the Meet switch. A session the host never
    /// told, or must tell again, has no entry, so the next relay tells it.
    switch_notices: HashMap<String, SwitchNotice>,
    /// The stop request this host last sent for each session, kept until the worker confirms its
    /// id with `stop_applied`. A request that is not here, or differs (the user pressed Stop
    /// again), is sent at the next relay. A new host starts empty, so it sends every request the
    /// worker never confirmed.
    stops_in_flight: HashMap<String, StopRequest>,
    /// When the stop and pause relays last ran. `None` runs them at the next turn.
    last_relay: Option<Instant>,
    /// The Meet tab videos this port writes into call folders.
    tab_videos: TabVideos,
}

/// Where the host is in telling one session the Meet switch, `Paused` or `Recording`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchNotice {
    /// Sent; the worker has not confirmed it stored the state.
    Sent(CallStatusState),
    /// The worker answered `call_status_applied` with this state.
    Confirmed(CallStatusState),
}

impl SwitchNotice {
    /// The notice after the worker confirmed `state`. A confirmation of an older state than the
    /// one in flight changes nothing.
    fn confirm(self, state: CallStatusState) -> Self {
        match self {
            Self::Sent(sent) if sent == state => Self::Confirmed(state),
            Self::Sent(_) | Self::Confirmed(_) => self,
        }
    }

    const fn state(self) -> CallStatusState {
        match self {
            Self::Sent(state) | Self::Confirmed(state) => state,
        }
    }
}

impl Port {
    fn hold(&mut self, session_id: &str) {
        if !self.held_sessions.iter().any(|held| held == session_id) {
            self.held_sessions.push(session_id.to_owned());
        }
    }

    /// Answers a hello. Only a hello at this host's protocol opens the port.
    fn greet(&mut self, protocol: u32, sessions: &[String]) -> HostMessage {
        if protocol != PROTOCOL_VERSION {
            return HostMessage::ProtocolMismatch {
                host_protocol: PROTOCOL_VERSION,
                app_version: env!("CARGO_PKG_VERSION"),
            };
        }
        self.is_welcomed = true;
        for session_id in sessions {
            self.hold(session_id);
        }
        HostMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            app_version: env!("CARGO_PKG_VERSION"),
            open_sessions: Vec::new(),
        }
    }
}

/// Reads frames from `from_extension` until it ends and answers each on `to_extension`. An
/// event is acked only after `enqueue` returned `Ok`. A frame that is not JSON ends the port: the
/// extension never writes one. A known frame that does not decode is skipped, and an event is
/// answered `rejected`, so it cannot block the frames behind it. Once the extension has said
/// hello, the host also sends a `stop_session` for each stop request of a session it holds (kept
/// until the worker confirms its id), and a `call_status` `paused` or `recording` for each held
/// session after hello and on each change, checked on a 1 s timer. While Meet is paused, an event
/// whose decoded kind does not pass a pause (`WhilePaused`) is answered `rejected` with reason
/// `paused` and not stored. A `hello` on another protocol version is answered `protocol_mismatch`
/// and the host ends. An event the Meet parser cannot read is stored as it came, so a newer
/// extension loses no line.
///
/// A thread reads the port, so a stop request goes out while the extension is silent. It ends
/// with the process, which is the host's whole life.
///
/// # Errors
///
/// Returns the I/O error, or the outbox error when a commit fails. No ack was sent for that
/// event.
pub fn serve<R: Read + Send + 'static, W: Write>(
    from_extension: R,
    to_extension: &mut W,
    outbox: &Outbox,
    data_dir: &Path,
) -> Result<(), HostError> {
    let (frames, incoming) = mpsc::channel();
    std::thread::spawn(move || {
        let mut from_extension = from_extension;
        loop {
            let frame = read_frame(&mut from_extension, FrameFlow::FromExtension);
            let is_last = !matches!(frame, Ok(Some(_)));
            if frames.send(frame).is_err() || is_last {
                return;
            }
        }
    });
    let mut port = Port {
        is_welcomed: false,
        held_sessions: Vec::new(),
        switch_notices: HashMap::new(),
        stops_in_flight: HashMap::new(),
        last_relay: None,
        tab_videos: TabVideos::new(data_dir),
    };
    loop {
        let wait = port
            .last_relay
            .map_or(STOP_POLL, |at| STOP_POLL.saturating_sub(at.elapsed()));
        match incoming.recv_timeout(wait) {
            Ok(frame) => {
                let Some(frame) = frame? else {
                    port.tab_videos.close_all();
                    return Ok(());
                };
                if let Some(reply) = answer(&frame, outbox, data_dir, &mut port)? {
                    send(to_extension, &reply)?;
                    // Frames from a peer on another version mean something else, so none is
                    // stored or answered after the refusal.
                    if matches!(reply, HostMessage::ProtocolMismatch { .. }) {
                        return Ok(());
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        if port.is_welcomed && port.last_relay.is_none_or(|at| at.elapsed() >= STOP_POLL) {
            relay_stops(to_extension, outbox, &mut port)?;
            relay_pause(to_extension, outbox, &mut port)?;
            port.last_relay = Some(Instant::now());
        }
    }
}

/// Sends each stop request of a held session once per host, with its request id. The request
/// stays in the outbox until the worker confirms that id, so a frame lost with the port, or a
/// worker that ended before it stored the stop, gets the stop again from the next host; the
/// worker applies each id once.
fn relay_stops<W: Write>(
    to_extension: &mut W,
    outbox: &Outbox,
    port: &mut Port,
) -> Result<(), HostError> {
    for request in outbox.stop_requests_for(&port.held_sessions)? {
        if port.stops_in_flight.get(&request.session_id) == Some(&request) {
            continue;
        }
        let stop = HostMessage::StopSession {
            session_id: request.session_id.clone(),
            request_id: request.request_id(),
        };
        send(to_extension, &stop)?;
        port.stops_in_flight
            .insert(request.session_id.clone(), request);
    }
    Ok(())
}

/// The worker stored the stop `request_id`. The request in flight is done when it is that one; a
/// confirmation of an older id leaves a newer Stop in flight.
fn confirm_stop(
    outbox: &Outbox,
    port: &mut Port,
    session_id: &str,
    request_id: i64,
) -> Result<(), HostError> {
    let is_in_flight = port
        .stops_in_flight
        .get(session_id)
        .is_some_and(|request| request.request_id() == request_id);
    if is_in_flight && let Some(request) = port.stops_in_flight.remove(session_id) {
        outbox.forget_stop_request(&request)?;
    }
    Ok(())
}

/// The worker stored the switch state it was sent.
fn confirm_switch(port: &mut Port, session_id: &str, state: CallStatusState) {
    if let Some(notice) = port.switch_notices.get_mut(session_id) {
        *notice = notice.confirm(state);
    }
}

/// Tells each held session the current Meet switch once, and again each time it changes. A sent
/// state counts as told until the worker confirms or a paused tab sends content. A new host has
/// told nobody, so it sends the state after `hello` even when no change happened: a tab
/// paused by an earlier host would never resume otherwise.
fn relay_pause<W: Write>(
    to_extension: &mut W,
    outbox: &Outbox,
    port: &mut Port,
) -> Result<(), HostError> {
    let state = if outbox.switch_log()?.is_paused(SourceKind::Meet) {
        CallStatusState::Paused
    } else {
        CallStatusState::Recording
    };
    for session_id in &port.held_sessions {
        if port
            .switch_notices
            .get(session_id)
            .is_some_and(|notice| notice.state() == state)
        {
            continue;
        }
        send(
            to_extension,
            &HostMessage::CallStatus {
                session_id: session_id.clone(),
                state,
            },
        )?;
        port.switch_notices
            .insert(session_id.clone(), SwitchNotice::Sent(state));
    }
    Ok(())
}

fn send<W: Write>(to_extension: &mut W, message: &HostMessage) -> Result<(), HostError> {
    write_frame(
        to_extension,
        FrameFlow::ToExtension,
        &serde_json::to_vec(message).map_err(HostError::Encode)?,
    )?;
    Ok(())
}

fn answer(
    frame: &[u8],
    outbox: &Outbox,
    data_dir: &Path,
    port: &mut Port,
) -> Result<Option<HostMessage>, HostError> {
    let envelope: Envelope = serde_json::from_slice(frame).map_err(HostError::Decode)?;
    if !ExtensionMessage::TYPES.contains(&envelope.kind.as_str()) {
        return Ok(None);
    }
    let message: ExtensionMessage = match serde_json::from_slice(frame) {
        Ok(message) => message,
        Err(_) => return Ok(undecodable(frame, &envelope.kind)),
    };
    Ok(Some(match message {
        ExtensionMessage::Ping => HostMessage::Pong,
        ExtensionMessage::Hello {
            protocol, sessions, ..
        } => port.greet(protocol, &sessions),
        ExtensionMessage::GetAppearance => HostMessage::Appearance {
            appearance: read_appearance(data_dir),
        },
        ExtensionMessage::CallStatusApplied { session_id, state } => {
            confirm_switch(port, &session_id, state);
            return Ok(None);
        }
        ExtensionMessage::StopApplied {
            session_id,
            request_id,
        } => {
            confirm_stop(outbox, port, &session_id, request_id)?;
            return Ok(None);
        }
        ExtensionMessage::VideoFragment(fragment) => {
            // The hello is the version gate, as for events.
            if port.is_welcomed {
                port.tab_videos.take_gated_fragment(outbox, &fragment)?;
            }
            return Ok(None);
        }
        ExtensionMessage::VideoState(state) => {
            port.tab_videos.take_state(&state);
            return Ok(None);
        }
        ExtensionMessage::Event { .. } if !port.is_welcomed => {
            // The version gate is the hello. An event before it is not answered, so the
            // extension keeps it unacked and sends it again after its hello.
            tracing::warn!(
                error.kind = "native_host.event_before_hello",
                "an event arrived on a port that did not say hello; it is not stored"
            );
            return Ok(None);
        }
        ExtensionMessage::Event {
            seq,
            session_id,
            event,
        } => take_event(outbox, port, session_id, seq, &event)?,
    }))
}

/// Stores one event from the tab, or refuses it: a session id that cannot name an observation,
/// or a kind a pause of Meet holds back.
fn take_event(
    outbox: &Outbox,
    port: &mut Port,
    session_id: String,
    seq: u64,
    event: &serde_json::Value,
) -> Result<HostMessage, HostError> {
    let decoded = match decode_event(&session_id, seq, event, Timestamp::now()) {
        Ok(decoded) => decoded,
        Err(error) => {
            return Ok(HostMessage::Rejected {
                session_id,
                seq,
                reason: error.to_string(),
            });
        }
    };
    port.hold(&session_id);
    let reason = match admit(outbox, &session_id, decoded)? {
        Admission::Store(upload) => {
            outbox.enqueue(upload)?;
            return Ok(HostMessage::Ack { session_id, seq });
        }
        Admission::Refused(Refusal::Stopped) => "stopped",
        Admission::Refused(Refusal::PausedContent) => {
            // A tab that sends content while paused has not applied the pause, whatever it
            // confirmed before (a popup Resume, a reload, a relay it never heard). Forgetting its
            // notice makes the next relay tell it the current state again; the worker resends
            // `titled` on that edge.
            port.switch_notices.remove(&session_id);
            "paused"
        }
        Admission::Refused(Refusal::PausedUnread) => "paused",
    };
    Ok(HostMessage::Rejected {
        session_id,
        seq,
        reason: reason.to_owned(),
    })
}

/// A known frame type whose fields do not decode. An event that names its session and seq is
/// answered `rejected`, so the extension drops it; anything else is skipped. The serde message
/// can quote the frame, so neither the reply nor the log carries it.
fn undecodable(frame: &[u8], kind: &str) -> Option<HostMessage> {
    tracing::warn!(
        error.kind = "native_host.frame_undecodable",
        "a native message frame did not decode"
    );
    if kind != "event" {
        return None;
    }
    let fields: serde_json::Value = serde_json::from_slice(frame).ok()?;
    Some(HostMessage::Rejected {
        session_id: fields.get("session_id")?.as_str()?.to_owned(),
        seq: fields.get("seq")?.as_u64()?,
        reason: "the event frame does not match the native messaging protocol".to_owned(),
    })
}
