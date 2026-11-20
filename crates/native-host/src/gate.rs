//! What the host does with one decoded event: store it or refuse it. A session is judged once, at
//! its `call_started`, against the Meet pause (decision 72): a call that started while Meet was
//! paused is declined, and the decline is stored, so every later event of it is refused whatever
//! the pause says by then. A pause never reaches inside a call that records.
//!
//! The user's Stop is separate: content captured after the desktop's Stop is refused by its
//! capture time, since a line can wait in a tab or worker queue across a host outage.

use lifefs_core::{CallAdmission, SourceKind};
use lifefs_outbox::{Outbox, OutboxError, PendingUpload};

use crate::event::{DecodedEvent, EventContent, EventReading};

pub enum Admission {
    Store(PendingUpload),
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Content captured after the user stopped the session in the desktop app.
    Stopped,
    /// The session's call started while Meet was paused.
    Declined,
}

/// The gate for one event of `session_id`.
pub fn admit(
    outbox: &Outbox,
    session_id: &str,
    decoded: DecodedEvent,
) -> Result<Admission, OutboxError> {
    if outbox.is_session_declined(session_id)? {
        return Ok(Admission::Refused(Refusal::Declined));
    }
    if let Some(started_at) = decoded.call_start_at() {
        match outbox.source_pause(SourceKind::Meet)?.admits(started_at) {
            CallAdmission::Record => {}
            CallAdmission::Decline => {
                outbox.decline_session(session_id, started_at)?;
                log_declined();
                return Ok(Admission::Refused(Refusal::Declined));
            }
        }
    }
    if decoded.content() != EventContent::NoContent
        && is_stopped_when_captured(outbox, session_id, &decoded)?
    {
        return Ok(Admission::Refused(Refusal::Stopped));
    }
    if matches!(decoded.reading, EventReading::Unreadable) {
        log_unreadable();
    }
    Ok(Admission::Store(decoded.upload))
}

/// Whether the user stopped the session in the desktop app at or before the event's capture,
/// while the extension has not yet confirmed the stop. A tab that never heard the stop (a host
/// outage) keeps capturing and resends those lines on the next port, so the tab gate alone
/// cannot refuse them. A confirmed stop is forgotten, so a popup Resume records again.
fn is_stopped_when_captured(
    outbox: &Outbox,
    session_id: &str,
    decoded: &DecodedEvent,
) -> Result<bool, OutboxError> {
    let Some(stopped_at) = outbox.stop_requested_at(session_id)? else {
        return Ok(false);
    };
    Ok(decoded
        .captured_at()
        .is_none_or(|captured_at| captured_at >= stopped_at))
}

fn log_declined() {
    tracing::info!("declined a Meet call that started while Meet was paused");
}

fn log_unreadable() {
    tracing::warn!(
        error.kind = "native_host.event_unreadable",
        "stored a Meet event the host's parser cannot read; the server classifies it"
    );
}
