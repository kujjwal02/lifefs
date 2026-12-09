use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_outbox::{Outbox, OutboxError};

use crate::event::{check_session_id, decode_event};
use crate::frame_reader::{self, PortFrame, QueuedFrame, ReadFrame, log_queue_drops};
use crate::frames::{FrameFlow, write_frame};
use crate::gate::{Admission, Refusal, admit};
use crate::message::{ExtensionMessage, HostMessage, RejectionReason};
use crate::port::{Port, PortPhase, checked_session_list};
use crate::presence::{note_alive, note_hello};
use crate::session_join;

/// How often the host looks for stop requests the desktop wrote. A timer sets
/// it, not an idle port: a tab in a busy call sends frames faster than once a second.
const STOP_POLL: Duration = Duration::from_secs(1);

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

/// Reads frames from `from_extension` until it ends and answers each on `to_extension`. An event is
/// acked only after `enqueue` returned `Ok`. A frame that is not JSON ends the port: the extension
/// never writes one. A frame over the 8 MB limit is read, dropped and logged, and the port goes
/// on. A known frame that does not decode is skipped, and an event is answered
/// `rejected`, so it cannot block the frames behind it. Once the extension has said hello, the host
/// also sends a `stop_session` or `resume_session` for each desktop request of a session it holds
/// (kept until the worker confirms its id), checked on a 1 s timer. A session whose `call_started`
/// came while Meet was paused is declined, and each of its events is answered `rejected` with
/// reason `declined` and not stored. Each event of a session whose `call_started` never came is
/// answered `rejected` with reason `unjudged`. A `hello` on another protocol version is answered
/// `protocol_mismatch` and the host ends. A tab video that waits for a click becomes a click
/// request the desktop answers with a press of the extension's shortcut (decision 91). An event the
/// Meet parser cannot read is stored as it came, so a newer extension loses no line. On the same
/// timer the host sends `settings` when the desktop changed what the extension acts on.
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
    dump_dir: &Path,
) -> Result<(), HostError> {
    let (incoming, queue_drops) = frame_reader::spawn(from_extension);
    let mut port = Port::new(data_dir, dump_dir);
    let ended = serve_port(
        &incoming,
        to_extension,
        outbox,
        data_dir,
        &mut port,
        &queue_drops,
    );
    log_queue_drops(&queue_drops);
    port.clicks.settle_all(outbox, &port.held_sessions);
    // The detectors read the close as the extension and every call's port going away.
    port.lines.note_closed(Instant::now());
    ended
}

fn serve_port<W: Write>(
    incoming: &mpsc::Receiver<QueuedFrame>,
    to_extension: &mut W,
    outbox: &Outbox,
    data_dir: &Path,
    port: &mut Port,
    queue_drops: &AtomicU64,
) -> Result<(), HostError> {
    loop {
        log_queue_drops(queue_drops);
        let wait = port
            .last_relay
            .map_or(STOP_POLL, |at| STOP_POLL.saturating_sub(at.elapsed()));
        match incoming.recv_timeout(wait) {
            Ok(frame) => match frame? {
                None => {
                    port.tab_videos.close_all();
                    return Ok(());
                }
                Some(PortFrame::Oversized { length_bytes }) => log_oversized(length_bytes),
                Some(PortFrame::Message(frame)) => {
                    if let Some(reply) = answer(frame, outbox, data_dir, port)? {
                        send(to_extension, &reply)?;
                        // Frames from a peer on another version mean something else, so none is
                        // stored or answered after the refusal.
                        if matches!(reply, HostMessage::ProtocolMismatch { .. }) {
                            return Ok(());
                        }
                    }
                }
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        port.release_ended_sessions();
        let PortPhase::Welcomed { settings_sent } = &port.phase else {
            continue;
        };
        if port.last_relay.is_none_or(|at| at.elapsed() >= STOP_POLL) {
            port.in_flight
                .relay(to_extension, outbox, &port.held_sessions)?;
            if let Some(settings) = port.settings.changed_meet_settings(settings_sent) {
                send(
                    to_extension,
                    &HostMessage::Settings {
                        settings: settings.clone(),
                    },
                )?;
                port.phase = PortPhase::Welcomed {
                    settings_sent: settings,
                };
            }
            let now = Instant::now();
            port.lines.tick(now);
            if let Some(calls) = port.call_status.due(&port.lines, now) {
                send(to_extension, &HostMessage::CallStatus { calls })?;
            }
            port.last_relay = Some(now);
            port.seen = note_alive(outbox, port.seen);
        }
    }
}

pub(crate) fn send<W: Write>(to_extension: &mut W, message: &HostMessage) -> Result<(), HostError> {
    write_frame(
        to_extension,
        FrameFlow::ToExtension,
        &serde_json::to_vec(message).map_err(HostError::Encode)?,
    )?;
    Ok(())
}

fn answer(
    read: ReadFrame,
    outbox: &Outbox,
    data_dir: &Path,
    port: &mut Port,
) -> Result<Option<HostMessage>, HostError> {
    let ReadFrame {
        bytes: frame,
        envelope,
    } = read;
    let envelope = envelope.map_err(HostError::Decode)?;
    let frame = frame.as_slice();
    if !ExtensionMessage::TYPES.contains(&envelope.kind.as_str()) {
        return Ok(None);
    }
    let Ok(message) = serde_json::from_slice::<ExtensionMessage>(frame) else {
        return Ok(undecodable(frame, &envelope.kind));
    };
    Ok(Some(match message {
        ExtensionMessage::Ping => HostMessage::Pong,
        ExtensionMessage::Hello {
            protocol,
            extension_version,
            sessions,
            browser,
        } => {
            port.seen = note_hello(
                outbox,
                protocol,
                extension_version.as_deref(),
                browser.as_deref(),
            );
            let sessions = checked_session_list(sessions);
            // A reconnect after a host restart: the held sessions began under the earlier host.
            for session_id in &sessions {
                session_join::join_from_outbox(outbox, &mut port.lines, session_id)?;
            }
            port.greet(protocol, &sessions, data_dir)
        }
        ExtensionMessage::GetAppearance => HostMessage::Appearance {
            appearance: port.settings.appearance(),
        },
        quiet @ (ExtensionMessage::StopApplied { .. }
        | ExtensionMessage::ResumeApplied { .. }
        | ExtensionMessage::VideoFragment(_)
        | ExtensionMessage::VideoState(_)
        | ExtensionMessage::Telemetry(_)
        | ExtensionMessage::PagesAway { .. }) => {
            take_unanswered(outbox, port, quiet)?;
            return Ok(None);
        }
        ExtensionMessage::Event { .. } if !port.is_welcomed() => {
            log_event_before_hello();
            return Ok(None);
        }
        ExtensionMessage::Event {
            seq,
            session_id,
            event,
        } => take_event(outbox, port, session_id, seq, &event)?,
    }))
}

/// Takes a message the host sends no answer to.
fn take_unanswered(
    outbox: &Outbox,
    port: &mut Port,
    message: ExtensionMessage,
) -> Result<(), HostError> {
    match message {
        ExtensionMessage::StopApplied {
            session_id,
            request_id,
        } => port
            .in_flight
            .confirm_stop(outbox, &session_id, request_id)?,
        ExtensionMessage::ResumeApplied {
            session_id,
            request_id,
        } => port
            .in_flight
            .confirm_resume(outbox, &session_id, request_id)?,
        ExtensionMessage::VideoFragment(fragment) => {
            // The hello is the version gate, as for events.
            if port.is_welcomed() && is_video_session_valid(&fragment.session_id) {
                port.tab_videos.take_gated_fragment(outbox, &fragment)?;
            }
        }
        ExtensionMessage::VideoState(state) => {
            if !is_video_session_valid(&state.session_id) {
                return Ok(());
            }
            let is_held = port.held_sessions.contains(&state.session_id);
            port.tab_videos.take_state(&state, is_held);
            if port.is_welcomed() {
                port.clicks
                    .follow_capture_state(outbox, &port.held_sessions, &state);
            }
        }
        ExtensionMessage::Telemetry(telemetry) => port.take_telemetry(&telemetry),
        ExtensionMessage::PagesAway { session_ids } => {
            if port.is_welcomed() {
                port.lines
                    .note_pages_away(&checked_session_list(session_ids), Instant::now());
            }
        }
        // `answer` answers these.
        ExtensionMessage::Ping
        | ExtensionMessage::Hello { .. }
        | ExtensionMessage::GetAppearance
        | ExtensionMessage::Event { .. } => {}
    }
    Ok(())
}

/// Whether a video frame's session id can name a session. Each id gets its own video state on
/// the host, so an id no event could carry is refused before it takes any.
fn is_video_session_valid(session_id: &str) -> bool {
    let is_valid = check_session_id(session_id).is_ok();
    if !is_valid {
        tracing::debug!(
            error.kind = "native_host.video_session_invalid",
            "skipped a tab video frame whose session id cannot name a session"
        );
    }
    is_valid
}

/// Stores one event from the tab, or refuses it: a session id that cannot name an observation,
/// an event of a declined session, or content after the desktop's Stop.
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
            // The reason is a static description of the id's shape, never the id itself.
            tracing::warn!(
                error.kind = "native_host.event_invalid",
                exception.message = %error,
                "refused a Meet event whose session id cannot name an observation"
            );
            return Ok(HostMessage::Rejected {
                session_id,
                seq,
                reason: RejectionReason::Invalid,
            });
        }
    };
    port.hold(&session_id);
    let call_started_at = decoded.call_start_at();
    let meeting_code = decoded.meeting_code().map(str::to_owned);
    let reason = match admit(outbox, &session_id, decoded)? {
        Admission::Store { upload, reading } => {
            outbox.enqueue(upload)?;
            if let Some(at) = call_started_at {
                port.tab_videos.note_call_started(&session_id, at);
            }
            if let Some(meeting_code) = meeting_code {
                port.lines.note_call_started(&session_id, &meeting_code);
            }
            session_join::join_from_outbox(outbox, &mut port.lines, &session_id)?;
            port.clicks.note_recorded(outbox, &session_id);
            port.lines
                .note_stored(&session_id, &reading, Instant::now());
            return Ok(HostMessage::Ack { session_id, seq });
        }
        Admission::Refused(Refusal::Stopped) => RejectionReason::Stopped,
        Admission::Refused(Refusal::Declined) => RejectionReason::Declined,
        Admission::Refused(Refusal::Unjudged) => {
            if port.unjudged_sessions.insert(session_id.clone()) {
                log_unjudged();
            }
            RejectionReason::Unjudged
        }
    };
    Ok(HostMessage::Rejected {
        session_id,
        seq,
        reason,
    })
}

/// The extension bounds what it queues far below the frame limit, so an oversized frame is a page
/// that got past those bounds or a fault. The size is the only field: the bytes are gone.
fn log_oversized(length_bytes: u64) {
    tracing::warn!(
        error.kind = "native_host.frame_oversized",
        native_message.frame_bytes = length_bytes,
        "dropped a native message frame over the size limit"
    );
}

/// The version gate is the hello. An event before it is not answered, so the extension keeps it
/// unacked and sends it again after its hello.
fn log_event_before_hello() {
    tracing::warn!(
        error.kind = "native_host.event_before_hello",
        "an event arrived on a port that did not say hello; it is not stored"
    );
}

fn log_unjudged() {
    tracing::warn!(
        error.kind = "native_host.session_unjudged",
        "refused the Meet events of a session whose call start never reached the host"
    );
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
        reason: RejectionReason::Invalid,
    })
}
