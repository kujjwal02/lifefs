//! The lines and sessions of a call: which call each stored line belongs to, which call a
//! session's next line goes to, and whether the session's source still holds the call.

use std::str::FromStr;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{
    Call, CallEndReason, CallId, CallSession, ClosedSet, ObservationId, SessionSpan, SourceKind,
};
use sqlx::PgConnection;
use time::OffsetDateTime;

use super::CallIntake;
use crate::{Error, Result, clock};

/// The `call_sessions.state` text of a session.
const fn state_text(session: CallSession) -> &'static str {
    match session {
        CallSession::Attached => "attached",
        CallSession::Ended { .. } => "ended",
    }
}

/// A session from its `state`, `end_reason` and `ended_at` columns. A CHECK keeps them whole.
fn from_columns(
    state: &str,
    end_reason: Option<String>,
    ended_at: Option<OffsetDateTime>,
) -> Result<CallSession> {
    match (state, end_reason, ended_at) {
        ("attached", None, None) => Ok(CallSession::Attached),
        ("ended", Some(reason), Some(at)) => Ok(CallSession::Ended {
            reason: CallEndReason::from_str(&reason)?,
            at: clock::from_db(at, "ended_at")?,
        }),
        _ => Err(Error::Corrupt {
            field: "call_sessions.state",
        }),
    }
}

/// Whether a line joins the call's meeting input, or only its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UseInNote {
    Yes,
    No,
}

/// Records that the line belongs to `call`, and moves its session by core's
/// [`CallSession::after_line`]. Returns the session as it was before the line.
pub(super) async fn add_line(
    connection: &mut PgConnection,
    call: CallId,
    observation: ObservationId,
    source: SourceKind,
    stream_key: &str,
    intake: &CallIntake,
    use_in_note: UseInNote,
) -> Result<CallSession> {
    sqlx::query!(
        "INSERT INTO call_lines (observation_id, call_id, is_input) VALUES ($1, $2, $3)",
        observation.as_uuid(),
        call.as_uuid(),
        use_in_note == UseInNote::Yes,
    )
    .execute(&mut *connection)
    .await?;
    let before = session(connection, source, stream_key).await?;
    let after = before.after_line(&intake.line, intake.at);
    write_moved(connection, source, stream_key, before, after).await?;
    Ok(before)
}

/// The session's state, under a row lock.
pub(super) async fn session(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
) -> Result<CallSession> {
    let found = sqlx::query!(
        "SELECT state, end_reason, ended_at FROM call_sessions
         WHERE source_kind = $1 AND stream_key = $2 FOR UPDATE",
        source.as_str(),
        stream_key,
    )
    .fetch_one(connection)
    .await?;
    from_columns(&found.state, found.end_reason, found.ended_at)
}

/// Writes `after` when the move changed the session.
async fn write_moved(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    before: CallSession,
    after: CallSession,
) -> Result<()> {
    if after == before {
        return Ok(());
    }
    write(connection, source, stream_key, after).await
}

async fn write(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    session: CallSession,
) -> Result<()> {
    let (reason, ended_at) = end_columns(session)?;
    let written = sqlx::query!(
        "UPDATE call_sessions SET state = $3, end_reason = $4, ended_at = $5
         WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
        state_text(session),
        reason,
        ended_at,
    )
    .execute(connection)
    .await?;
    // A move keyed by a wrong source would change nothing and say nothing.
    if written.rows_affected() != 1 {
        return Err(Error::Corrupt {
            field: "call_sessions.source_kind",
        });
    }
    Ok(())
}

/// The `end_reason` and `ended_at` columns of a session.
fn end_columns(session: CallSession) -> Result<(Option<&'static str>, Option<OffsetDateTime>)> {
    Ok(match session {
        CallSession::Attached => (None, None),
        CallSession::Ended { reason, at } => (
            Some(<&'static str>::from(reason)),
            Some(clock::to_db(at, "ended_at")?),
        ),
    })
}

/// Moves a session to a new call, by core's [`CallSession::relinked`]. Its earlier lines stay
/// with the call they reached.
pub(super) async fn relink(
    connection: &mut PgConnection,
    source: SourceKind,
    stream_key: &str,
    call: CallId,
) -> Result<()> {
    let after = CallSession::relinked();
    let (reason, ended_at) = end_columns(after)?;
    sqlx::query!(
        "UPDATE call_sessions SET call_id = $3, linked_at = now(), state = $4, end_reason = $5,
             ended_at = $6
         WHERE source_kind = $1 AND stream_key = $2",
        source.as_str(),
        stream_key,
        call.as_uuid(),
        state_text(after),
        reason,
        ended_at,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// A rejoin undid the call's drop end at `ended_at`. Each other session moves by core's
/// [`CallSession::after_sibling_rejoin`]: one silent through the drop takes it as its end.
pub(super) async fn end_silent_siblings(
    connection: &mut PgConnection,
    call: CallId,
    rejoining: (SourceKind, &str),
    reason: CallEndReason,
    ended_at: Timestamp,
) -> Result<()> {
    let (source, rejoining_key) = rejoining;
    for (stream_key, span) in spans(connection, call).await? {
        if stream_key == rejoining_key {
            continue;
        }
        let after = span
            .session
            .after_sibling_rejoin(span.last_line_at, reason, ended_at);
        write_moved(connection, source, &stream_key, span.session, after).await?;
    }
    Ok(())
}

/// The ends the call's sessions reported, by capture time.
pub(super) async fn ends_of(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<(CallEndReason, Timestamp)>> {
    let rows = sqlx::query!(
        r#"SELECT end_reason AS "end_reason!", ended_at AS "ended_at!" FROM call_sessions
           WHERE call_id = $1 AND state = 'ended'"#,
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
             WHERE s.call_id = $1 AND s.state = 'attached'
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

/// The tray stopped `call` at `at`: each session moves by core's
/// [`CallSession::after_tray_stop`], so a line it sends before it hears of the stop joins the
/// call's record and opens no new call. `source` is the call's source.
pub(super) async fn stop_sessions(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    at: Timestamp,
) -> Result<()> {
    for (stream_key, span) in spans(connection, call).await? {
        let after = span.session.after_tray_stop(at);
        write_moved(connection, source, &stream_key, span.session, after).await?;
    }
    Ok(())
}

/// After a session's own Stop line ended `call` (a popup Stop, said or settled): every other
/// session takes the Stop as the tray's Stop gives it, so a silent tab's later line joins the
/// record and opens no new call (decision 104). Any other end changes no session.
pub(super) async fn stop_sessions_after_user_stop(
    connection: &mut PgConnection,
    call: CallId,
    source: SourceKind,
    ended: &Call,
) -> Result<()> {
    match ended {
        Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        } => stop_sessions(connection, call, source, *ended_at).await,
        Call::Ended { .. }
        | Call::Detected { .. }
        | Call::Recording { .. }
        | Call::Paused { .. } => Ok(()),
    }
}

/// The newest line time, by capture time, of each attached session of `call`.
pub(super) async fn unended_last_lines(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<Timestamp>> {
    let rows = sqlx::query_scalar!(
        r#"SELECT max(o.observed_at) AS "last_at!" FROM call_sessions s
           JOIN observations o ON o.source_id = s.source_kind AND o.stream_key = s.stream_key
           WHERE s.call_id = $1 AND s.state = 'attached'
           GROUP BY s.source_kind, s.stream_key"#,
        call.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|last_at| clock::from_db(last_at, "last_at"))
        .collect()
}

/// Every session of `call` with its first and newest line, by capture time, keyed by stream key.
pub(super) async fn spans(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<(String, SessionSpan)>> {
    let rows = sqlx::query!(
        r#"SELECT s.stream_key, s.state, s.end_reason, s.ended_at,
                  seen.first_at AS "first_at!", seen.last_at AS "last_at!"
           FROM call_sessions s
           JOIN LATERAL (SELECT min(o.observed_at) AS first_at, max(o.observed_at) AS last_at
                         FROM observations o
                         WHERE o.source_id = s.source_kind AND o.stream_key = s.stream_key) seen
             ON true
           WHERE s.call_id = $1"#,
        call.as_uuid(),
    )
    .fetch_all(connection)
    .await?;
    rows.into_iter()
        .map(|found| {
            let span = SessionSpan {
                first_line_at: clock::from_db(found.first_at, "first_at")?,
                last_line_at: clock::from_db(found.last_at, "last_at")?,
                session: from_columns(&found.state, found.end_reason, found.ended_at)?,
            };
            Ok((found.stream_key, span))
        })
        .collect()
}

/// The newest line of `call`, by capture time.
pub(super) async fn last_line_at(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Option<Timestamp>> {
    let last_at = sqlx::query_scalar!(
        "SELECT max(o.observed_at) FROM call_lines l
         JOIN observations o ON o.id = l.observation_id
         WHERE l.call_id = $1",
        call.as_uuid(),
    )
    .fetch_one(connection)
    .await?;
    last_at.map(|at| clock::from_db(at, "last_at")).transpose()
}

/// Moves the sessions `stream_keys` of `source` from call `from` to call `to`, with the lines
/// they gave `from`.
pub(super) async fn move_sessions(
    connection: &mut PgConnection,
    from: CallId,
    to: CallId,
    source: SourceKind,
    stream_keys: &[String],
) -> Result<()> {
    sqlx::query!(
        "UPDATE call_lines l SET call_id = $2
         FROM observations o
         WHERE l.call_id = $1 AND o.id = l.observation_id
           AND o.source_id = $3 AND o.stream_key = ANY($4)",
        from.as_uuid(),
        to.as_uuid(),
        source.as_str(),
        stream_keys,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE call_sessions SET call_id = $2, linked_at = now()
         WHERE call_id = $1 AND source_kind = $3 AND stream_key = ANY($4)",
        from.as_uuid(),
        to.as_uuid(),
        source.as_str(),
        stream_keys,
    )
    .execute(connection)
    .await?;
    Ok(())
}
