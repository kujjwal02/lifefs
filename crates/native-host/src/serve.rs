use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_outbox::{Outbox, OutboxError};

use crate::click_request::follow_capture_state;
use crate::event::decode_event;
use crate::frames::{FrameFlow, read_frame, write_frame};
use crate::gate::{Admission, Refusal, admit};
use crate::message::{ExtensionMessage, HostMessage, RejectionReason};
use crate::port::{Port, PortPhase};
use crate::presence::{note_alive, note_hello};

/// How often the host looks for stop requests the desktop wrote. A timer sets
/// it, not an idle port: a tab in a busy call sends frames faster than once a second.
const STOP_POLL: Duration = Duration::from_secs(1);

/// Frames that may wait between the reading thread and the serving loop: about 96 s of video, as
/// mc's tab video sink. A fuller queue means the disk or the outbox stalls. The reading thread
/// then drops the newest video fragment, as mc does, and waits for room for any other frame:
/// events are acked only after storage, so none is lost.
const FRAME_QUEUE_DEPTH: usize = 48;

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

/// Reads frames from `from_extension` until it ends and answers each on `to_extension`. An event is
/// acked only after `enqueue` returned `Ok`. A frame that is not JSON ends the port: the extension
/// never writes one. A known frame that does not decode is skipped, and an event is answered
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
) -> Result<(), HostError> {
    let (frames, incoming) = mpsc::sync_channel(FRAME_QUEUE_DEPTH);
    let queue_drops = Arc::new(AtomicU64::new(0));
    let reader_drops = Arc::clone(&queue_drops);
    std::thread::spawn(move || {
        let mut from_extension = from_extension;
        loop {
            let frame = read_frame(&mut from_extension, FrameFlow::FromExtension);
            let is_last = !matches!(frame, Ok(Some(_)));
            let is_sent = if is_droppable_video(&frame) {
                // A full queue drops the fragment; only a closed one ends the thread.
                match frames.try_send(frame) {
                    Err(TrySendError::Full(_)) => {
                        reader_drops.fetch_add(1, Ordering::Relaxed);
                        true
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                    Ok(()) => true,
                }
            } else {
                frames.send(frame).is_ok()
            };
            if !is_sent || is_last {
                return;
            }
        }
    });
    let mut port = Port::new(data_dir);
    let ended = serve_port(
        &incoming,
        to_extension,
        outbox,
        data_dir,
        &mut port,
        &queue_drops,
    );
    log_queue_drops(&queue_drops);
    // The detectors read the close as the extension and every call's port going away.
    port.lines.note_closed(Instant::now());
    ended
}

/// Whether the frame is a video fragment: the host sends no answer for one, and a lost one costs
/// two seconds of video.
fn is_droppable_video(frame: &io::Result<Option<Vec<u8>>>) -> bool {
    let Ok(Some(bytes)) = frame else {
        return false;
    };
    serde_json::from_slice::<Envelope>(bytes)
        .is_ok_and(|envelope| envelope.kind == "video_fragment")
}

/// Logs and clears the fragments the full queue dropped since the last call, so one burst gives
/// one line. The reading thread cannot log: it runs while the serving loop may be stalled.
fn log_queue_drops(queue_drops: &AtomicU64) {
    let fragments_dropped = queue_drops.swap(0, Ordering::Relaxed);
    if fragments_dropped > 0 {
        tracing::warn!(
            error.kind = "native_host.video_fragments_dropped",
            video.fragments_dropped = fragments_dropped,
            "the frame queue was full and dropped tab video fragments"
        );
    }
}

fn serve_port<W: Write>(
    incoming: &mpsc::Receiver<io::Result<Option<Vec<u8>>>>,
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
            Ok(frame) => {
                let Some(frame) = frame? else {
                    port.tab_videos.close_all();
                    return Ok(());
                };
                if let Some(reply) = answer(&frame, outbox, data_dir, port)? {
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
    frame: &[u8],
    outbox: &Outbox,
    data_dir: &Path,
    port: &mut Port,
) -> Result<Option<HostMessage>, HostError> {
    let envelope: Envelope = serde_json::from_slice(frame).map_err(HostError::Decode)?;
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
            if port.is_welcomed() {
                port.tab_videos.take_gated_fragment(outbox, &fragment)?;
            }
        }
        ExtensionMessage::VideoState(state) => {
            port.tab_videos.take_state(&state);
            if port.is_welcomed() {
                follow_capture_state(outbox, &state);
            }
        }
        ExtensionMessage::Telemetry(telemetry) => port.take_telemetry(&telemetry),
        ExtensionMessage::PagesAway { session_ids } => {
            if port.is_welcomed() {
                port.lines.note_pages_away(&session_ids);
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
