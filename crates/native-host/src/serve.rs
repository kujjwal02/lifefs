use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_outbox::{Outbox, OutboxError};

use crate::event::observation_of;
use crate::frames::{FrameFlow, read_frame, write_frame};
use crate::message::{CallStatusState, ExtensionMessage, HostMessage, PROTOCOL_VERSION};
use crate::settings::read_appearance;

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
    /// What each held session was last told: `true` for `paused`, `false` for `recording`. A
    /// session the host never told has no entry, so the first poll after `hello` tells it.
    told_paused: HashMap<String, bool>,
    /// When the stop and pause relays last ran. `None` runs them at the next turn.
    last_relay: Option<Instant>,
}

impl Port {
    fn hold(&mut self, session_id: &str) {
        if !self.held_sessions.iter().any(|held| held == session_id) {
            self.held_sessions.push(session_id.to_owned());
        }
    }
}

/// Reads frames from `from_extension` until it ends and answers each on `to_extension`. An
/// event is acked only after `enqueue` returned `Ok`. A frame that is not JSON ends the port: the
/// extension never writes one. A known frame that does not decode is skipped, and an event is
/// answered `rejected`, so it cannot block the frames behind it. Once the extension has said
/// hello, the host also sends a `call_status` for each stop request of a session it holds, and
/// `paused` or `recording` for each held session after hello and on each change, checked on a
/// 1 s timer. `call_started` passes through while paused.
/// While Meet is paused, every other event is answered `rejected` with reason `paused` and not stored.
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
        told_paused: HashMap::new(),
        last_relay: None,
    };
    loop {
        let wait = port
            .last_relay
            .map_or(STOP_POLL, |at| STOP_POLL.saturating_sub(at.elapsed()));
        match incoming.recv_timeout(wait) {
            Ok(frame) => {
                let Some(frame) = frame? else {
                    return Ok(());
                };
                if let Some(reply) = answer(&frame, outbox, data_dir, &mut port)? {
                    send(to_extension, &reply)?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        if port.is_welcomed && port.last_relay.is_none_or(|at| at.elapsed() >= STOP_POLL) {
            relay_stops(to_extension, outbox, &port.held_sessions)?;
            relay_pause(to_extension, outbox, &mut port)?;
            port.last_relay = Some(Instant::now());
        }
    }
}

/// A request is removed only after its frame is written, so a failed write keeps it for the next
/// host.
fn relay_stops<W: Write>(
    to_extension: &mut W,
    outbox: &Outbox,
    held_sessions: &[String],
) -> Result<(), HostError> {
    for request in outbox.stop_requests_for(held_sessions)? {
        let status = HostMessage::CallStatus {
            session_id: request.session_id.clone(),
            state: CallStatusState::Stopped,
        };
        send(to_extension, &status)?;
        outbox.forget_stop_request(&request)?;
    }
    Ok(())
}

/// Tells each held session the current Meet switch once, and again each time it changes. A new
/// host has told nobody, so it sends the state after `hello` even when no change happened: a tab
/// paused by an earlier host would never resume otherwise.
fn relay_pause<W: Write>(
    to_extension: &mut W,
    outbox: &Outbox,
    port: &mut Port,
) -> Result<(), HostError> {
    let is_paused = outbox.is_source_paused(SourceKind::Meet)?;
    for session_id in &port.held_sessions {
        if port.told_paused.get(session_id) == Some(&is_paused) {
            continue;
        }
        let state = if is_paused {
            CallStatusState::Paused
        } else {
            CallStatusState::Recording
        };
        send(
            to_extension,
            &HostMessage::CallStatus {
                session_id: session_id.clone(),
                state,
            },
        )?;
        port.told_paused.insert(session_id.clone(), is_paused);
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
        ExtensionMessage::Hello { sessions, .. } => {
            port.is_welcomed = true;
            for session_id in &sessions {
                port.hold(session_id);
            }
            HostMessage::Welcome {
                protocol: PROTOCOL_VERSION,
                app_version: env!("CARGO_PKG_VERSION"),
                open_sessions: Vec::new(),
            }
        }
        ExtensionMessage::GetAppearance => HostMessage::Appearance {
            appearance: read_appearance(data_dir),
        },
        ExtensionMessage::Event {
            seq,
            session_id,
            event,
        } if !is_call_started(&event) && outbox.is_source_paused(SourceKind::Meet)? => {
            // Nothing is recorded while paused, except `call_started`, which carries no speech and
            // gives the call its title and Meet code. The next poll tells the tab to pause.
            port.hold(&session_id);
            HostMessage::Rejected {
                session_id,
                seq,
                reason: "paused".to_owned(),
            }
        }
        ExtensionMessage::Event {
            seq,
            session_id,
            event,
        } => match observation_of(&session_id, seq, &event, Timestamp::now()) {
            Ok(upload) => {
                port.hold(&session_id);
                outbox.enqueue(upload)?;
                HostMessage::Ack { session_id, seq }
            }
            Err(error) => HostMessage::Rejected {
                session_id,
                seq,
                reason: error.to_string(),
            },
        },
    }))
}

fn is_call_started(event: &serde_json::Value) -> bool {
    event.get("kind").and_then(serde_json::Value::as_str) == Some("call_started")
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
