//! The lines and sessions of a call: which call each stored line belongs to, which call a
//! session's next line goes to, and whether the session's source still holds the call.

use jiff::SignedDuration;
use lifefs_core::{CallId, CallLine, ClosedSet, ObservationId, SourceKind};
use sqlx::PgConnection;

use crate::Result;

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
        "UPDATE call_sessions SET call_id = $3, linked_at = now(), state = 'attached'
         WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
        call.as_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Whether another session of `call` is attached and sent a line within `idle_timeout`, such
/// as a second tab on the same meeting. A heartbeat each minute keeps a live tab in this set.
pub(super) async fn has_other_live_session(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    stream_key: &str,
    idle_timeout: SignedDuration,
) -> Result<bool> {
    let idle_secs = idle_timeout.as_secs_f64();
    let is_held = sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM call_sessions s
             WHERE s.call_id = $1 AND s.state = 'attached'
               AND NOT (s.source_kind = $2 AND s.stream_key = $3)
               AND EXISTS (SELECT 1 FROM observations o
                           WHERE o.source_id = s.source_kind AND o.stream_key = s.stream_key
                             AND o.received_at > now() - make_interval(secs => $4)))
           AS "is_held!""#,
        call.as_uuid(),
        source.as_str(),
        stream_key,
        idle_secs,
    )
    .fetch_one(connection)
    .await?;
    Ok(is_held)
}
