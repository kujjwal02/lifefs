//! Whether a new Meet session continues a call this Mac records (decision 72 with decision 55).
//! A pause never reaches a meeting in progress, and a drop that rejoins is the same meeting: Meet
//! gives the rejoin a new session, which the server joins to the old call. So a session that
//! starts while Meet is paused still records when another recorded session of the same meeting
//! dropped, or is still open, within the rejoin window of its start. A deliberate end (Leave,
//! a closed tab, a kick, the user's Stop) leaves nothing to continue.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallEndReason, CallLimits, EndKind, SourceKind};
use lifefs_outbox::{Outbox, OutboxError};
use lifefs_source_meet::{CallEvent, read_lines};

/// Rows read from the end of a sibling session. Its `call_ended` is its last line, and a few
/// rows cover lines the parser cannot read and late lines after the end.
const NEWEST_ROWS_READ: usize = 20;

/// The server's rejoin window under its default idle limit. The host cannot read the server's
/// config, so a server with another idle limit joins over a slightly other window.
const REJOIN_WINDOW: SignedDuration =
    SignedDuration::from_millis(CallLimits::DEFAULT_REJOIN_WINDOW_MS as i64);

/// Where a recorded session of the meeting stands, from its newest stored lines.
enum SessionEnd {
    /// No `call_ended` yet: the session's page went away and the worker has not ended it, or
    /// it is a second tab. `last_at` is its newest line.
    Open {
        last_at: Timestamp,
    },
    Ended {
        kind: EndKind,
        at: Timestamp,
    },
    /// The user stopped it, and its end is still to come. A rejoin is not the user's call to
    /// record again.
    Stopped,
}

/// Whether the session `session_id`, which started at `started_at` in `meeting_code`, continues
/// a call another recorded session of the meeting holds. Only a session that started at or
/// before this one can hold it, so a late start of a call made in the pause never continues a
/// call that began after the resume.
pub fn continues_recorded_call(
    outbox: &Outbox,
    session_id: &str,
    meeting_code: &str,
    started_at: Timestamp,
) -> Result<bool, OutboxError> {
    for sibling in outbox.recorded_sessions_of_meeting(meeting_code, session_id, started_at)? {
        let continued_from = match session_end(outbox, &sibling)? {
            Some(SessionEnd::Open { last_at }) => last_at,
            Some(SessionEnd::Ended {
                kind: EndKind::Drop,
                at,
            }) => at,
            Some(
                SessionEnd::Ended {
                    kind: EndKind::Deliberate,
                    ..
                }
                | SessionEnd::Stopped,
            )
            | None => continue,
        };
        // A drop the worker ends after the rejoin started counts too, so only the gap after
        // the old session's last sign of life is limited.
        if started_at.duration_since(continued_from) <= REJOIN_WINDOW {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The end of `session_id` read from its newest stored lines, or `None` when the outbox holds no
/// line of it the parser reads.
fn session_end(outbox: &Outbox, session_id: &str) -> Result<Option<SessionEnd>, OutboxError> {
    if outbox.stop_requested_at(session_id)?.is_some() {
        return Ok(Some(SessionEnd::Stopped));
    }
    let mut last_at: Option<Timestamp> = None;
    let mut is_newest = true;
    for row in outbox.newest_stream_rows(SourceKind::Meet, session_id, NEWEST_ROWS_READ)? {
        // One line the parser cannot read must not hide the others.
        let Ok(lines) = read_lines(&[row.body.as_bytes()]) else {
            continue;
        };
        for line in lines {
            match &line.event {
                CallEvent::CallEnded { reason, at } => {
                    // An end lifefs leaves to its server is no act of the person, like an idle
                    // end.
                    let kind = reason
                        .call_end_reason()
                        .map_or(EndKind::Drop, CallEndReason::end_kind);
                    return Ok(Some(SessionEnd::Ended { kind, at: *at }));
                }
                CallEvent::RecordingStopped { .. } if is_newest => {
                    return Ok(Some(SessionEnd::Stopped));
                }
                // A stop is the session's state only as its newest line.
                CallEvent::RecordingStopped { .. }
                | CallEvent::CallStarted { .. }
                | CallEvent::Titled { .. }
                | CallEvent::Caption { .. }
                | CallEvent::Chat { .. }
                | CallEvent::Roster { .. }
                | CallEvent::Health { .. }
                | CallEvent::Heartbeat { .. }
                | CallEvent::RecordingResumed { .. }
                | CallEvent::Unknown => {}
            }
            if let Some(at) = line.event.at() {
                last_at = Some(last_at.map_or(at, |last| last.max(at)));
            }
            is_newest = false;
        }
    }
    Ok(last_at.map(|last_at| SessionEnd::Open { last_at }))
}
