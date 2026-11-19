//! What the host does with one decoded event: store it, store its known fields, or refuse it.
//! Every gate judges the event by when the tab captured it, not when it arrived: a line can wait
//! in a tab or worker queue across a host outage, and a pause or Stop made meanwhile must still
//! hold it back, while a line captured before them was recorded while recording (decision 54).

use lifefs_outbox::{Outbox, OutboxError, PendingUpload};

use crate::event::{DecodedEvent, EventReading, WhilePaused};

pub enum Admission {
    Store(PendingUpload),
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Content captured after the user stopped the session in the desktop app.
    Stopped,
    /// Content captured while Meet was paused. The tab has not applied the pause.
    PausedContent,
    /// A body the host cannot read, captured while Meet was paused. It may carry content.
    PausedUnread,
}

/// The gate for one event of `session_id`.
pub fn admit(
    outbox: &Outbox,
    session_id: &str,
    decoded: DecodedEvent,
) -> Result<Admission, OutboxError> {
    let while_paused = decoded.while_paused();
    if while_paused != WhilePaused::Stored
        && is_stopped_when_captured(outbox, session_id, &decoded)?
    {
        return Ok(Admission::Refused(Refusal::Stopped));
    }
    if !decoded.was_captured_while_paused(&outbox.switch_log()?) {
        if matches!(decoded.reading, EventReading::Unreadable) {
            log_unreadable();
        }
        return Ok(Admission::Store(decoded.upload));
    }
    Ok(match while_paused {
        WhilePaused::Stored => decoded
            .into_known_fields_upload()
            .map_or(Admission::Refused(Refusal::PausedUnread), Admission::Store),
        WhilePaused::RefusedContent => Admission::Refused(Refusal::PausedContent),
        WhilePaused::RefusedUnread => Admission::Refused(Refusal::PausedUnread),
    })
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

fn log_unreadable() {
    tracing::warn!(
        error.kind = "native_host.event_unreadable",
        "stored a Meet event the host's parser cannot read; the server classifies it"
    );
}
