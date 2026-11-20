//! Whether a new Meet session continues a call this Mac records (decision 72 with decision 55).
//! A pause never reaches a meeting in progress, and a drop that rejoins is the same meeting: Meet
//! gives the rejoin a new session, which the server joins to the old call. So a session that
//! starts while Meet is paused still records when another recorded session of the same meeting
//! dropped, or is still open, within the rejoin window of its start. A deliberate end (Leave,
//! a closed tab, a kick, the user's Stop) leaves nothing to continue.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallLimits, EndKind, SourceKind};
use lifefs_outbox::{Outbox, OutboxError};
use lifefs_source_meet::{CallEvent, read_lines};

/// The server's rejoin window under its default idle limit. The host cannot read the server's
/// config, so a server with another idle limit joins over a slightly other window.
const REJOIN_WINDOW: SignedDuration =
    SignedDuration::from_millis(CallLimits::DEFAULT_REJOIN_WINDOW_MS as i64);

/// Where a recorded session of the meeting stands, from its stored lines.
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
}

/// Whether the session `session_id`, which started at `started_at` in `meeting_code`, continues
/// a call another recorded session of the meeting holds.
pub fn continues_recorded_call(
    outbox: &Outbox,
    session_id: &str,
    meeting_code: &str,
    started_at: Timestamp,
) -> Result<bool, OutboxError> {
    for sibling in outbox.recorded_sessions_of_meeting(meeting_code, session_id)? {
        let continued_from = match session_end(outbox, &sibling)? {
            Some(SessionEnd::Open { last_at }) => last_at,
            Some(SessionEnd::Ended {
                kind: EndKind::Drop,
                at,
            }) => at,
            Some(SessionEnd::Ended {
                kind: EndKind::Deliberate,
                ..
            })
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

/// The end of `session_id` read from its stored lines, or `None` when the outbox holds no line
/// of it the parser reads.
fn session_end(outbox: &Outbox, session_id: &str) -> Result<Option<SessionEnd>, OutboxError> {
    let mut last_at: Option<Timestamp> = None;
    for row in outbox.stream_rows(SourceKind::Meet, session_id)? {
        // One line the parser cannot read must not hide the others.
        let Ok(lines) = read_lines(&[row.body.as_bytes()]) else {
            continue;
        };
        for line in lines {
            if let CallEvent::CallEnded { reason, at, .. } = &line.event {
                return Ok(Some(SessionEnd::Ended {
                    kind: reason.end_kind(),
                    at: *at,
                }));
            }
            if let Some(at) = line.event.at() {
                last_at = Some(last_at.map_or(at, |last| last.max(at)));
            }
        }
    }
    Ok(last_at.map(|last_at| SessionEnd::Open { last_at }))
}
