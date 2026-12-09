//! What the host does with one decoded event: store it or refuse it. A session is judged once, at
//! its `call_started`, against the Meet pause (decision 72), and the judgement is stored: every
//! later event of a declined call is refused whatever the pause says by then, and a pause never
//! reaches inside a call that records. A start that rejoins a recorded call after a drop
//! continues it and records. A session whose `call_started` never reached this Mac (the
//! tab dropped it from a full queue) has no judgement, and its events are refused as unjudged. So
//! is a session whose start or judgement is older than the kept span (7 days), so an event the
//! extension no longer knows the session of never takes a stored line's key.
//!
//! The user's Stop is separate: content captured after the desktop's Stop press is refused by its
//! capture time, since a line can wait in a tab or worker queue across a host outage.

use lifefs_core::{CallAdmission, SourceKind};
use lifefs_outbox::{Outbox, OutboxError, PendingUpload, is_judgeable};

use crate::continuation::continues_recorded_call;
use crate::event::{DecodedEvent, EventContent, EventReading};

pub enum Admission {
    /// The reading rides along for the detector lines, which read the event the host stores.
    Store {
        upload: PendingUpload,
        reading: Box<EventReading>,
    },
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Content captured after the user stopped the session in the desktop app.
    Stopped,
    /// The session's call started while Meet was paused.
    Declined,
    /// The session's `call_started` never reached this Mac, so its start time is unknown, or its
    /// start or judgement is past the kept span.
    Unjudged,
}

/// The gate for one event of `session_id`.
pub fn admit(
    outbox: &Outbox,
    session_id: &str,
    decoded: DecodedEvent,
) -> Result<Admission, OutboxError> {
    let admission = match (
        outbox.session_judgement(session_id)?,
        decoded.call_start_at(),
    ) {
        (Some(admission), _) => admission,
        (None, Some(started_at)) if !is_judgeable(started_at, jiff::Timestamp::now()) => {
            return Ok(Admission::Refused(Refusal::Unjudged));
        }
        (None, Some(started_at)) => {
            let meeting_code = decoded.meeting_code();
            let judged = judge_start(outbox, session_id, meeting_code, started_at)?;
            let admission = outbox.judge_session(session_id, meeting_code, started_at, judged)?;
            if admission == CallAdmission::Decline {
                log_declined();
            }
            admission
        }
        (None, None) => return Ok(Admission::Refused(Refusal::Unjudged)),
    };
    match admission {
        CallAdmission::Record => {}
        CallAdmission::Decline => return Ok(Admission::Refused(Refusal::Declined)),
    }
    if decoded.content() != EventContent::NoContent
        && is_stopped_when_captured(outbox, session_id, &decoded)?
    {
        return Ok(Admission::Refused(Refusal::Stopped));
    }
    if matches!(decoded.reading, EventReading::Unreadable) {
        log_unreadable();
    }
    Ok(Admission::Store {
        upload: decoded.upload,
        reading: Box::new(decoded.reading),
    })
}

/// The judgement of a session's start: the pause, except that a start which continues a call
/// this Mac records (a rejoin after a drop) records, since the pause never reaches a meeting in
/// progress.
fn judge_start(
    outbox: &Outbox,
    session_id: &str,
    meeting_code: Option<&str>,
    started_at: jiff::Timestamp,
) -> Result<CallAdmission, OutboxError> {
    match outbox.source_pause(SourceKind::Meet)?.admits(started_at) {
        CallAdmission::Record => Ok(CallAdmission::Record),
        CallAdmission::Decline => {
            // A start with no code names no meeting to continue.
            let Some(meeting_code) = meeting_code else {
                return Ok(CallAdmission::Decline);
            };
            if continues_recorded_call(outbox, session_id, meeting_code, started_at)? {
                log_continued();
                Ok(CallAdmission::Record)
            } else {
                Ok(CallAdmission::Decline)
            }
        }
    }
}

fn log_continued() {
    tracing::info!(
        "recorded a Meet session that continues a call in progress while Meet is paused"
    );
}

/// Whether the user stopped the session in the desktop app at or before the event's capture,
/// while the extension has not yet confirmed the stop. A tab that never heard the stop (a host
/// outage) keeps capturing and resends those lines on the next port, so the tab gate alone
/// cannot refuse them. A confirmed stop is forgotten, so a popup Resume records again. Content
/// captured between a Stop and the menu's Resume of it is refused for good, since such a tab
/// sends it after the Resume (decision 104). Content with no capture time counts as stopped
/// while a stop request waits, and for good once the session has a Stop-to-Resume stretch, since
/// nothing places it outside the stretch.
fn is_stopped_when_captured(
    outbox: &Outbox,
    session_id: &str,
    decoded: &DecodedEvent,
) -> Result<bool, OutboxError> {
    let Some(captured_at) = decoded.captured_at() else {
        return Ok(outbox.stop_requested_at(session_id)?.is_some()
            || outbox.has_stop_stretch(session_id)?);
    };
    if outbox.is_between_stop_and_resume(session_id, captured_at)? {
        return Ok(true);
    }
    Ok(outbox
        .stop_requested_at(session_id)?
        .is_some_and(|stopped_at| captured_at >= stopped_at))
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
