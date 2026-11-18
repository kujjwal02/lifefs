use std::io::{self, Read, Write};
use std::path::Path;

use jiff::Timestamp;
use lifefs_outbox::{Outbox, OutboxError};

use crate::event::observation_of;
use crate::frames::{FrameFlow, read_frame, write_frame};
use crate::message::{ExtensionMessage, HostMessage, PROTOCOL_VERSION};
use crate::settings::read_appearance;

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
/// extension never writes one.
///
/// # Errors
///
/// Returns the I/O error, or the outbox error when a commit fails. No ack was sent for that
/// event.
pub fn serve<R: Read, W: Write>(
    from_extension: &mut R,
    to_extension: &mut W,
    outbox: &Outbox,
    data_dir: &Path,
) -> Result<(), HostError> {
    while let Some(frame) = read_frame(from_extension, FrameFlow::FromExtension)? {
        let envelope: Envelope = serde_json::from_slice(&frame)?;
        if !ExtensionMessage::TYPES.contains(&envelope.kind.as_str()) {
            continue;
        }
        let message: ExtensionMessage = serde_json::from_slice(&frame)?;
        let reply = match message {
            ExtensionMessage::Ping => Some(HostMessage::Pong),
            ExtensionMessage::Hello { .. } => Some(HostMessage::Welcome {
                protocol: PROTOCOL_VERSION,
                app_version: env!("CARGO_PKG_VERSION"),
                open_sessions: Vec::new(),
            }),
            ExtensionMessage::GetAppearance => Some(HostMessage::Appearance {
                appearance: read_appearance(data_dir),
            }),
            ExtensionMessage::Event {
                seq,
                session_id,
                event,
            } => Some(
                match observation_of(&session_id, seq, &event, Timestamp::now()) {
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
            ),
        };
        if let Some(reply) = reply {
            write_frame(
                to_extension,
                FrameFlow::ToExtension,
                &serde_json::to_vec(&reply)?,
            )?;
        }
    }
    Ok(())
}
