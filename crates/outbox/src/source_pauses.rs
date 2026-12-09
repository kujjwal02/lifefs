//! The pause of each device source on this Mac (decision 72), and the judgement of each Meet
//! session. The desktop writes a pause or a resume; the native host, another process, reads it
//! once per Meet session at `call_started` and stores the judgement, so a later event of the
//! session is judged the same whatever the pause says by then. A session with no judgement never
//! showed its start to this Mac, and records nothing.
//!
//! A pause is stored as spans, one row each, with the open span's `resumed_at_ms` empty. Every
//! closed span a call start could still fall in is kept, so a start that waited in a tab across a
//! host outage and two pauses is judged by its own span.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAdmission, PauseSpan, SourceKind, SourcePause, SourcePauseEvent};
use rusqlite::{OptionalExtension as _, params};

use crate::{Outbox, OutboxError};

/// How long a Meet session's judgement lasts. A tab keeps an unsent `call_started` in memory for
/// as long as it stays open, which the Mac cannot see. A Meet session lasts hours and a tab open
/// for a week is not a call, so a start older than this is never judged, and a judgement older
/// than this reads as none: its span and its judgement are dropped. The extension keeps an ended
/// session for twice this, so an event it no longer knows can only meet an unjudged session.
pub const JUDGED_STARTS_SPAN: SignedDuration = SignedDuration::from_hours(7 * 24);

/// Whether a call that started at `started_at` is young enough to judge at `now`.
#[must_use]
pub fn is_judgeable(started_at: Timestamp, now: Timestamp) -> bool {
    now.duration_since(started_at) <= JUDGED_STARTS_SPAN
}

/// The user's pause or resume of a source. The outbox stamps it once the write holds the
/// database lock. A time taken before a wait for the lock would let a Meet start in that wait be
/// judged before the commit, by the old state, though its time falls in the new span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseChange {
    Pause,
    Resume,
}

impl PauseChange {
    const fn at(self, at: Timestamp) -> SourcePauseEvent {
        match self {
            Self::Pause => SourcePauseEvent::Pause { at },
            Self::Resume => SourcePauseEvent::Resume { at },
        }
    }
}

fn oldest_judged_ms(now: Timestamp) -> i64 {
    now.checked_sub(JUDGED_STARTS_SPAN)
        .map_or(0, Timestamp::as_millisecond)
}

impl Outbox {
    /// The pause of `source` now.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptPause` for a row this build cannot read.
    pub fn source_pause(&self, source: SourceKind) -> Result<SourcePause, OutboxError> {
        self.read(|transaction| read_pause(transaction, source))
    }

    /// Applies the user's pause or resume of `source`, at the time the write takes the database
    /// lock, and returns the new state. Drops closed spans no judged start can fall in. Commits
    /// before it returns.
    ///
    /// # Errors
    ///
    /// Returns the database error, `CorruptPause`, or `InvalidPause` for a pause of a paused
    /// source or a resume of one that is not paused.
    pub fn step_source_pause(
        &self,
        source: SourceKind,
        change: PauseChange,
    ) -> Result<SourcePause, OutboxError> {
        let name: &'static str = source.into();
        self.write(|transaction| {
            let now = Timestamp::now();
            let event = change.at(now);
            read_pause(transaction, source)?.step(event)?;
            match event {
                SourcePauseEvent::Pause { at } => transaction.execute(
                    "INSERT INTO source_pause_spans (source, paused_at_ms) VALUES (?1, ?2)",
                    params![name, at.as_millisecond()],
                )?,
                SourcePauseEvent::Resume { at } => transaction.execute(
                    "UPDATE source_pause_spans SET resumed_at_ms = ?2
                     WHERE source = ?1 AND resumed_at_ms IS NULL",
                    params![name, at.as_millisecond()],
                )?,
            };
            transaction.execute(
                "DELETE FROM source_pause_spans WHERE source = ?1 AND resumed_at_ms < ?2",
                params![name, oldest_judged_ms(now)],
            )?;
            read_pause(transaction, source)
        })
    }

    /// Stores the one judgement of the Meet session `session_id`, made at its `call_started`, with
    /// the meeting code it names (`None` when the host could not read the start) and its start.
    /// The first judgement holds: a replayed start does not judge again. Drops judgements past
    /// the kept span. Commits before it returns, and returns the judgement that holds.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptJudgement`.
    pub fn judge_session(
        &self,
        session_id: &str,
        meeting_code: Option<&str>,
        started_at: Timestamp,
        admission: CallAdmission,
    ) -> Result<CallAdmission, OutboxError> {
        let now = Timestamp::now();
        let oldest_kept_ms = oldest_judged_ms(now);
        self.write(|transaction| {
            // An expired judgement goes first, so it cannot hold the key against this one.
            transaction.execute(
                "DELETE FROM session_judgements WHERE judged_at_ms < ?1",
                params![oldest_kept_ms],
            )?;
            transaction.execute(
                "INSERT INTO session_judgements
                     (session_id, admission, judged_at_ms, meeting_code, started_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (session_id) DO NOTHING",
                params![
                    session_id,
                    admission_name(admission),
                    now.as_millisecond(),
                    meeting_code,
                    started_at.as_millisecond()
                ],
            )?;
            read_judgement(transaction, session_id, oldest_kept_ms)?
                .ok_or(OutboxError::CorruptJudgement)
        })
    }

    /// The judgement of the Meet session `session_id`, or `None` when its `call_started` never
    /// reached this Mac or its judgement is past the kept span.
    ///
    /// # Errors
    ///
    /// Returns the database error, or `CorruptJudgement` for a value this build cannot read.
    pub fn session_judgement(
        &self,
        session_id: &str,
    ) -> Result<Option<CallAdmission>, OutboxError> {
        let oldest_kept_ms = oldest_judged_ms(Timestamp::now());
        self.read(|transaction| read_judgement(transaction, session_id, oldest_kept_ms))
    }

    /// The meeting code the `call_started` of the recorded Meet session `session_id` named, or
    /// `None` when the session is unjudged, declined, past the kept span, or its start named no
    /// code. A judgement outlives the sent rows of its session (`JUDGED_STARTS_SPAN` against
    /// `KEPT_SENT`), so a session that reconnects late still finds its call.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn session_meeting_code(&self, session_id: &str) -> Result<Option<String>, OutboxError> {
        let oldest_kept_ms = oldest_judged_ms(Timestamp::now());
        self.read(|transaction| {
            let code = transaction
                .query_row(
                    "SELECT meeting_code FROM session_judgements
                     WHERE session_id = ?1 AND admission = 'record' AND judged_at_ms >= ?2",
                    params![session_id, oldest_kept_ms],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
                .filter(|code| !code.is_empty());
            Ok(code)
        })
    }
}

impl Outbox {
    /// The other recorded Meet sessions of `meeting_code` judged in the kept span that started at
    /// or before `started_at`, for the host to tell whether a session starting then continues one
    /// of their calls. A session the upgrade judged with no stored start counts as earlier.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub fn recorded_sessions_of_meeting(
        &self,
        meeting_code: &str,
        session_id: &str,
        started_at: Timestamp,
    ) -> Result<Vec<String>, OutboxError> {
        let oldest_kept_ms = oldest_judged_ms(Timestamp::now());
        self.read(|transaction| {
            let mut statement = transaction.prepare_cached(
                "SELECT session_id FROM session_judgements
                 WHERE meeting_code = ?1 AND admission = 'record' AND session_id <> ?2
                   AND (started_at_ms IS NULL OR started_at_ms <= ?3)
                   AND judged_at_ms >= ?4
                 ORDER BY judged_at_ms DESC",
            )?;
            let sessions = statement
                .query_map(
                    params![
                        meeting_code,
                        session_id,
                        started_at.as_millisecond(),
                        oldest_kept_ms
                    ],
                    |row| row.get(0),
                )?
                .collect::<Result<Vec<String>, _>>()?;
            Ok(sessions)
        })
    }
}

const fn admission_name(admission: CallAdmission) -> &'static str {
    match admission {
        CallAdmission::Record => "record",
        CallAdmission::Decline => "decline",
    }
}

fn read_judgement(
    transaction: &rusqlite::Transaction<'_>,
    session_id: &str,
    oldest_kept_ms: i64,
) -> Result<Option<CallAdmission>, OutboxError> {
    let stored = transaction
        .query_row(
            "SELECT admission FROM session_judgements
             WHERE session_id = ?1 AND judged_at_ms >= ?2",
            params![session_id, oldest_kept_ms],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    stored
        .map(|name| match name.as_str() {
            "record" => Ok(CallAdmission::Record),
            "decline" => Ok(CallAdmission::Decline),
            _ => Err(OutboxError::CorruptJudgement),
        })
        .transpose()
}

/// The stored spans of `source` as one state, in the order the user made them, so a clock set
/// back between two pauses still reads. Only the newest span may be open.
fn read_pause(
    transaction: &rusqlite::Transaction<'_>,
    source: SourceKind,
) -> Result<SourcePause, OutboxError> {
    let name: &'static str = source.into();
    let corrupt = |field| OutboxError::CorruptPause {
        source_kind: name,
        field,
    };
    let mut statement = transaction.prepare_cached(
        "SELECT paused_at_ms, resumed_at_ms FROM source_pause_spans
         WHERE source = ?1 ORDER BY id",
    )?;
    let rows = statement
        .query_map(params![name], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut pause = SourcePause::NEVER_PAUSED;
    for (paused_at_ms, resumed_at_ms) in rows {
        let paused_at =
            Timestamp::from_millisecond(paused_at_ms).map_err(|_| corrupt("paused_at_ms"))?;
        pause = match (pause, resumed_at_ms) {
            (SourcePause::Recording { mut earlier }, Some(resumed_at_ms)) => {
                earlier.push(PauseSpan {
                    paused_at,
                    resumed_at: Timestamp::from_millisecond(resumed_at_ms)
                        .map_err(|_| corrupt("resumed_at_ms"))?,
                });
                SourcePause::Recording { earlier }
            }
            (SourcePause::Recording { earlier }, None) => SourcePause::Paused {
                since: paused_at,
                earlier,
            },
            // An open span that is not the newest.
            (SourcePause::Paused { .. }, _) => return Err(corrupt("resumed_at_ms")),
        };
    }
    Ok(pause)
}
