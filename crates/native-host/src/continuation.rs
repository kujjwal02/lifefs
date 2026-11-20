//! Whether a new Meet session continues a call this Mac records (decision 72 with decision 55).
//! A pause never reaches a meeting in progress, and a drop that rejoins is the same meeting: Meet
//! gives the rejoin a new session, which the server joins to the old call. So a session that
//! starts while Meet is paused still records when another recorded session of the same meeting
//! dropped, or is still open, within the rejoin window of its start. A deliberate end (Leave,
//! a closed tab, a kick, the user's Stop) leaves nothing to continue.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallEndReason, CallLimits, EndKind};
use lifefs_outbox::{MarkKinds, Outbox, OutboxError};
use lifefs_source_meet::{CallEvent, MeetEnd, read_lines};
use strum::VariantNames;

/// The server's rejoin window under its default idle limit. The host cannot read the server's
/// config, so a server with another idle limit joins over a slightly other window.
const REJOIN_WINDOW: SignedDuration =
    SignedDuration::from_millis(CallLimits::DEFAULT_REJOIN_WINDOW_MS as i64);

/// The newest state of a recorded session of the meeting, at its newest sign of it.
#[derive(Clone, Copy)]
enum SessionState {
    /// No end yet and not stopped: a second tab still in the meeting, or a page that went away
    /// before the worker ended it. `at` is its newest line.
    Open { at: Timestamp },
    /// It ended or the user stopped it. A stop holds over a later end: a stopped tab that
    /// unloads ends as `page_unload`, and that is no drop to rejoin.
    Ended { kind: EndKind, at: Timestamp },
}

impl SessionState {
    const fn at(self) -> Timestamp {
        match self {
            Self::Open { at } | Self::Ended { at, .. } => at,
        }
    }

    /// Whether a session starting at `started_at` continues the call this state holds.
    fn is_continued_by(self, started_at: Timestamp) -> bool {
        match self {
            Self::Open { at }
            | Self::Ended {
                kind: EndKind::Drop,
                at,
            } => started_at.duration_since(at) <= REJOIN_WINDOW,
            Self::Ended {
                kind: EndKind::Deliberate,
                ..
            } => false,
        }
    }
}

/// Whether the session `session_id`, which started at `started_at` in `meeting_code`, continues
/// a call another recorded session of the meeting holds. Only a session that started at or
/// before this one can hold it, so a late start of a call made in the pause never continues a
/// call that began after the resume. Each sibling is judged by its lines and its stop at or
/// before `started_at`: a stop or an end after this start, such as a second tab that left a
/// moment later, says nothing of the meeting this start joined. The sibling with the newest sign
/// of life decides: after a drop, a rejoin and a Leave, the Leave holds and the old drop does not.
pub fn continues_recorded_call(
    outbox: &Outbox,
    session_id: &str,
    meeting_code: &str,
    started_at: Timestamp,
) -> Result<bool, OutboxError> {
    let mut newest: Option<SessionState> = None;
    for sibling in outbox.recorded_sessions_of_meeting(meeting_code, session_id, started_at)? {
        if let Some(state) = session_state(outbox, &sibling, started_at)? {
            newest = Some(match newest {
                Some(held) if held.at() >= state.at() => held,
                Some(_) | None => state,
            });
        }
    }
    Ok(newest.is_some_and(|state| state.is_continued_by(started_at)))
}

/// The wire kinds of the events `session_state` matches below, other than the newest line.
const MARK_KINDS: [&str; 3] = ["call_ended", "recording_stopped", "recording_resumed"];

/// The one `CallEvent::VARIANTS` entry with no time (`CallEvent::at` is `None` for it).
const UNTIMED_KIND: &str = "unknown";

/// The state of `session_id` at `until` from its stored lines up to then, or `None` when the
/// outbox holds no line of it the parser reads. The outbox hands back only its ends, stops,
/// resumes and newest line, which are all the state needs.
fn session_state(
    outbox: &Outbox,
    session_id: &str,
    until: Timestamp,
) -> Result<Option<SessionState>, OutboxError> {
    // A desktop Stop the worker has not confirmed holds over the lines, from its time on.
    let stop_requested_at = outbox
        .stop_requested_at(session_id)?
        .filter(|at| *at <= until);
    // When the newest stop or resume line is a stop: the time of that stop.
    let mut line_stopped_at: Option<Timestamp> = None;
    let mut ended: Option<(EndKind, Timestamp)> = None;
    let mut last_at: Option<Timestamp> = None;
    let timed: Vec<&str> = CallEvent::VARIANTS
        .iter()
        .copied()
        .filter(|kind| *kind != UNTIMED_KIND)
        .collect();
    let kinds = MarkKinds {
        marks: &MARK_KINDS,
        timed: &timed,
    };
    for row in outbox.meet_session_marks_until(session_id, until, kinds)? {
        // One line the parser cannot read must not hide the others.
        let Ok(lines) = read_lines(&[row.body.as_bytes()]) else {
            continue;
        };
        for line in lines {
            match &line.event {
                CallEvent::CallEnded { reason, at } => {
                    let kind = match reason.end() {
                        MeetEnd::Source(source_end) => CallEndReason::from(source_end).end_kind(),
                        MeetEnd::UserStopped => CallEndReason::UserStopped.end_kind(),
                        // The extension never writes a server-decided end. The server leaves the
                        // call open on one, so it may later idle out as a drop; the host reads it
                        // as deliberate, which declines rather than records.
                        MeetEnd::LeftToServer => EndKind::Deliberate,
                    };
                    ended = Some((kind, *at));
                }
                CallEvent::RecordingStopped { at } => line_stopped_at = Some(*at),
                CallEvent::RecordingResumed { .. } => line_stopped_at = None,
                CallEvent::CallStarted { .. }
                | CallEvent::Titled { .. }
                | CallEvent::Caption { .. }
                | CallEvent::Chat { .. }
                | CallEvent::Roster { .. }
                | CallEvent::Health { .. }
                | CallEvent::Heartbeat { .. }
                | CallEvent::Unknown => {}
            }
            if let Some(at) = line.event.at() {
                last_at = Some(last_at.map_or(at, |last| last.max(at)));
            }
        }
    }
    let Some(last_at) = last_at else {
        return Ok(None);
    };
    Ok(Some(match (stop_requested_at.or(line_stopped_at), ended) {
        (Some(at), _) => SessionState::Ended {
            kind: EndKind::Deliberate,
            at: at.max(last_at),
        },
        (None, Some((kind, at))) => SessionState::Ended { kind, at },
        (None, None) => SessionState::Open { at: last_at },
    }))
}
