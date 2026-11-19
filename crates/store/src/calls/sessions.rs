//! The lines and sessions of a call: which call each stored line belongs to, which call a
//! session's next line goes to, and whether the session's source still holds the call.

use std::str::FromStr;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallEndReason, CallId, CallLine, ClosedSet, ObservationId, SourceKind};
use sqlx::PgConnection;

use crate::{Result, clock};

/// Whether a session's source still holds its call. Stored in `call_sessions.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Attached,
    Ended,
}

impl SessionState {
    const fn as_str(self) -> &'static str {
        match self {
            SessionState::Attached => "attached",
            SessionState::Ended => "ended",
        }
    }

    /// The state a line leaves its session in, or `None` for a line that says nothing.
    const fn after(line: &CallLine) -> Option<Self> {
        match line {
            CallLine::SourceEnded(_) | CallLine::UserStopped => Some(SessionState::Ended),
            CallLine::Opened { .. }
            | CallLine::Heard(_)
            | CallLine::Titled { .. }
            | CallLine::PauseRequested
            | CallLine::ResumeRequested => Some(SessionState::Attached),
            CallLine::Unrecognised => None,
        }
    }
}

/// Whether a line joins the call's meeting input, or only its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UseInNote {
    Yes,
    No,
}

/// Records that the line belongs to `call`, and the state the line leaves its session in.
pub(super) async fn add_line(
    connection: &mut PgConnection,
    call: CallId,
    observation: ObservationId,
    source: SourceKind,
    stream_key: &str,
    line: &CallLine,
    use_in_note: UseInNote,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO call_lines (observation_id, call_id, is_input) VALUES ($1, $2, $3)",
        observation.as_uuid(),
        call.as_uuid(),
        use_in_note == UseInNote::Yes,
    )
    .execute(&mut *connection)
    .await?;
    let Some(state) = SessionState::after(line) else {
        return Ok(());
    };
    sqlx::query!(
        "UPDATE call_sessions SET state = $3
         WHERE source_kind = $1 AND stream_key = $2 AND state <> $3",
        source.as_str(),
        stream_key,
        state.as_str(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Moves a session to a new call. Its earlier lines stay with the call they reached.
pub(super) async fn relink(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    call: CallId,
) -> Result<()> {
    sqlx::query!(
        "UPDATE call_sessions SET call_id = $3, linked_at = now(), state = 'attached',
             end_reason = NULL, ended_at = NULL
         WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
        call.as_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Records a session's own end, by capture time. The call's end is decided from these.
pub(super) async fn set_end(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    reason: CallEndReason,
    at: Timestamp,
) -> Result<()> {
    let ended_at = clock::to_db(at, "ended_at")?;
    let reason: &'static str = reason.into();
    sqlx::query!(
        "UPDATE call_sessions SET end_reason = $3, ended_at = $4
         WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
        reason,
        ended_at,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// A rejoin undid the call's drop end at `ended_at`. Each other session with no end of its own and
/// no line after that end was silent through it, so it died unseen: it takes the drop as its end
/// and no longer holds the call.
pub(super) async fn end_silent_siblings(
    connection: &mut PgConnection,
    call: CallId,
    rejoining: (SourceKind, &str),
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let ended_at = clock::to_db(ended_at, "ended_at")?;
    let reason: &'static str = reason.into();
    sqlx::query!(
        "UPDATE call_sessions s SET end_reason = $4, ended_at = $5
         WHERE s.call_id = $1 AND s.end_reason IS NULL
           AND NOT (s.source_kind = $2 AND s.stream_key = $3)
           AND NOT EXISTS (SELECT 1 FROM observations o
                           WHERE o.source_id = s.source_kind AND o.stream_key = s.stream_key
                             AND o.observed_at > $5)",
        call.as_uuid(),
        rejoining.0.as_str(),
        rejoining.1,
        reason,
        ended_at,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The ends the call's sessions reported, by capture time.
pub(super) async fn ends_of(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<(CallEndReason, Timestamp)>> {
    let rows = sqlx::query!(
        r#"SELECT end_reason AS "end_reason!", ended_at AS "ended_at!" FROM call_sessions
           WHERE call_id = $1 AND end_reason IS NOT NULL AND ended_at IS NOT NULL"#,
        call.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|found| {
            Ok((
                CallEndReason::from_str(&found.end_reason)?,
                clock::from_db(found.ended_at, "ended_at")?,
            ))
        })
        .collect()
}

/// Whether another session of `call` holds it at `ended_at`, a session's end time: attached,
/// started before that end, and heard within `live_window` of it. Capture times, not receive
/// times, so a backlog upload reads the same as live lines: a sibling that died unseen stops
/// holding two heartbeats after its last line, and a session that started after the end (the
/// next meeting, uploaded first) never held it.
pub(super) async fn has_other_live_session(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    stream_key: &str,
    ended_at: Timestamp,
    live_window: SignedDuration,
) -> Result<bool> {
    let ended_at = clock::to_db(ended_at, "ended_at")?;
    let live_secs = live_window.as_secs_f64();
    let is_held = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM call_sessions s
             JOIN LATERAL (SELECT min(o.observed_at) AS first_at, max(o.observed_at) AS last_at
                           FROM observations o
                           WHERE o.source_id = s.source_kind AND o.stream_key = s.stream_key) seen
               ON true
             WHERE s.call_id = $1 AND s.state = 'attached' AND s.end_reason IS NULL
               AND NOT (s.source_kind = $2 AND s.stream_key = $3)
               AND seen.first_at <= $4
               AND seen.last_at > $4 - make_interval(secs => $5))
           AS "is_held!""#,
        call.as_uuid(),
        source.as_str(),
        stream_key,
        ended_at,
        live_secs,
    )
    .fetch_one(connection)
    .await?;
    Ok(is_held)
}
