use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_outbox::{Outbox, OutboxError};

use crate::event::observation_of;
use crate::frames::{FrameFlow, read_frame, write_frame};
use crate::message::{CallStatusState, ExtensionMessage, HostMessage, PROTOCOL_VERSION};
use crate::settings::read_appearance;

/// How often the host looks for stop requests the desktop wrote.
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
    #[error("cannot encode a reply: {0}")]
    Encode(#[from] serde_json::Error),
}

/// Reads frames from `from_extension` until it ends and answers each on `to_extension`. An
/// event is acked only after `enqueue` returned `Ok`. A frame that is not JSON ends the port: the
/// extension never writes one. Once the extension has said hello, the host also sends a
/// `call_status` for each stop request in the outbox file, checked every second.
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
    let mut is_welcomed = false;
    loop {
        match incoming.recv_timeout(STOP_POLL) {
            Ok(frame) => {
                let Some(frame) = frame? else {
                    return Ok(());
                };
                if let Some(reply) = answer(&frame, outbox, data_dir, &mut is_welcomed)? {
                    send(to_extension, &reply)?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if is_welcomed {
                    for session_id in outbox.take_stop_requests()? {
                        let status = HostMessage::CallStatus {
                            session_id,
                            state: CallStatusState::Stopped,
                        };
                        send(to_extension, &status)?;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn send<W: Write>(to_extension: &mut W, message: &HostMessage) -> Result<(), HostError> {
    write_frame(
        to_extension,
        FrameFlow::ToExtension,
        &serde_json::to_vec(message)?,
    )?;
    Ok(())
}

fn answer(
    frame: &[u8],
    outbox: &Outbox,
    data_dir: &Path,
    is_welcomed: &mut bool,
) -> Result<Option<HostMessage>, HostError> {
    let envelope: Envelope = serde_json::from_slice(frame)?;
    if !ExtensionMessage::TYPES.contains(&envelope.kind.as_str()) {
        return Ok(None);
    }
    let message: ExtensionMessage = serde_json::from_slice(frame)?;
    Ok(Some(match message {
        ExtensionMessage::Ping => HostMessage::Pong,
        ExtensionMessage::Hello { .. } => {
            *is_welcomed = true;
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
        } => match observation_of(&session_id, seq, &event, Timestamp::now()) {
            Ok(upload) => {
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
