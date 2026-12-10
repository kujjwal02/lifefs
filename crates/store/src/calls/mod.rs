//! The call book: each Meet or huddle observation finds or opens its call, and `core::call::step`
//! moves it, in the transaction that stores the observation. A call that ends gets a meeting, the
//! frozen set of its line ids, and a queued `Transcribe` job. A server restart ends no call; the
//! idle sweep ends calls that got no line for the idle timeout while the server could store lines.
//!
//! Every write takes one transaction-level advisory lock, so two lines of one new session cannot
//! open two calls. Call traffic is a few lines a second, so one lock costs nothing.

mod book;
mod capture_call;
mod end;
mod join;
mod late_route;
pub(crate) mod read;
mod row;
mod sessions;
mod settle;
mod split;
mod stop;
mod withheld;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEvent, CallEventKind, CallId, CallLine, CallState, CallTransitionError, LineIntake,
    ObservationId, PipelineVersion, SourceKind,
};
use sqlx::PgConnection;

use crate::observations::put_in;
use crate::{Error, NewObservation, ObservationWrite, Result, Store, clock};

pub use capture_call::CaptureCall;
pub use read::{NoteProgress, RecentCall};

/// The lock every call book write holds. Any constant works; this one spells "call" in ASCII.
const CALL_BOOK_LOCK: i64 = 0x6361_6c6c;

/// What a Stop named by its session found (decision 118).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStop {
    /// The call that held the session at the press took the Stop, as [`Store::stop_call`] does.
    Stopped(CallRecord),
    /// No line of the session has reached the server yet.
    NoCall,
}

/// Since when the server could store lines, for the idle sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntakeOpen {
    /// The store just answered after the server's start or an outage: open from this sweep.
    ThisSweep,
    Since(Timestamp),
}

/// What one idle sweep did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleSweep {
    /// The sweep's time on the database clock.
    pub swept_at: Timestamp,
    pub ended_count: u64,
    /// Idle ends whose settle to a session's end `step` refused. The idle end stands.
    pub refused_settles: Vec<RefusedSettle>,
}

/// A settle of a call's drop end that `step` refused: the stored end stands. Kept for the log,
/// since a refusal writes no transition row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedSettle {
    pub call: CallId,
    pub error: CallTransitionError,
}

/// What storing one Meet or huddle line did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBookWrite {
    pub observation: ObservationWrite,
    /// The line settled no end: `step` refused it.
    pub refused_settle: Option<RefusedSettle>,
    /// The call the line's session joined or opened with this line. Call audio lines stored
    /// before the call opened belong to it now, so its speakers may need writing.
    pub joined_call: Option<CallId>,
}

/// A source line and its time, from the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallIntake {
    pub line: CallLine,
    pub at: Timestamp,
}

/// A call as the tray and the inspector read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRecord {
    pub id: CallId,
    pub source_kind: SourceKind,
    pub title: Option<String>,
    pub call: Call,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    /// The stream key of the session whose line joined the call last: the Meet tab session or
    /// the huddle id.
    pub session_id: String,
    /// Every session still attached to the call, oldest link first. A stop for the call goes to
    /// each: two tabs on one meeting share a call.
    pub session_ids: Vec<String>,
    /// The call's lines, from every session that sent it one.
    pub observation_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTransitionRecord {
    pub at: Timestamp,
    pub from: CallState,
    pub to: CallState,
    pub cause: CallEventKind,
    pub event: CallEvent,
    /// The observation that caused it; `None` for the sweeper and the tray Stop.
    pub observation: Option<ObservationId>,
}

impl Store {
    /// Stores a Meet or huddle observation and, when it is new, adds it to a call and moves the
    /// call, in one transaction. `book.rs` says which call a line joins; a line said after a
    /// user Stop is stored with no body (`withheld.rs`).
    ///
    /// # Errors
    /// As [`Store::put_observation`], and [`Error::Database`] when a call write fails.
    pub async fn put_call_observation(
        &self,
        new: &NewObservation,
        intake: &CallIntake,
        version: &PipelineVersion,
    ) -> Result<CallBookWrite> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let body = withheld::line_body(&mut transaction, new, intake).await?;
        let stored = withheld::stored(new, intake, body)?;
        let new = stored.as_ref();
        let written = put_in(&mut transaction, new, body.search_text()).await?;
        let (refused_settle, joined_call) = match written {
            ObservationWrite::Inserted(observation) => {
                let arrival = book::Arrival {
                    new,
                    intake,
                    observation,
                    body,
                    version,
                    limits: self.call_limits,
                };
                let session = (new.source_kind, new.stream_key.as_str());
                let linked_before = row::linked_call(&mut transaction, session).await?;
                let refused = book::route(&mut transaction, &arrival).await?;
                let linked_after = row::linked_call(&mut transaction, session).await?;
                (
                    refused,
                    linked_after.filter(|_| linked_after != linked_before),
                )
            }
            ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_) => (None, None),
        };
        transaction.commit().await?;
        Ok(CallBookWrite {
            observation: written,
            refused_settle,
            joined_call,
        })
    }

    /// A user Stop, from the tray, the API or MCP: ends the call with `user_stopped`, and each
    /// call a session of it is in now, as after a split moved the live tab into the next
    /// meeting. A call that ended for another reason takes the Stop at its own end time, or at
    /// the Stop's time for a drop end inside the rejoin window. A second Stop keeps the first
    /// Stop's time and stops only the next calls, started before it, that it left running
    /// (decision 104). Each session with no deliberate
    /// end of its own takes the stop as its end, so its lines before it hears of the stop open
    /// no new call (decision 55). The record is the named call, with every session the Stop
    /// ended, so the caller can tell each of them to stop.
    ///
    /// `pressed_at` is when the person pressed Stop, as the tray sends it. It is capped at the
    /// database clock and floored at the call's start, so a Stop the server learns after an
    /// outage ends the call at the press. With none, the Stop takes the time after the lock.
    ///
    /// # Errors
    /// [`Error::CallNotFound`].
    pub async fn stop_call(
        &self,
        id: CallId,
        pressed_at: Option<Timestamp>,
        version: &PipelineVersion,
    ) -> Result<CallRecord> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let row = row::by_id(&mut transaction, id)
            .await?
            .ok_or(Error::CallNotFound(id))?;
        // Taken after the lock: a line committed while the Stop waited is said before it.
        let now = clock::now_after_wait(&mut transaction).await?;
        let at = match pressed_at {
            None => now,
            Some(pressed_at) => stop::stop_time(&row, pressed_at, now)?,
        };
        let record =
            stop::stop_with_next(&mut transaction, &row, at, version, self.call_limits).await?;
        transaction.commit().await?;
        Ok(record)
    }

    /// A user Stop at `pressed_at` of the call that held the session `stream_key` of `source` at
    /// the press, for a call the Stop's client never saw listed: the Mac's menu during a server
    /// outage (decision 118). A split or a Resume since then may have moved the session into a
    /// later call; the Stop ends the call it was in, and a later call that started after the
    /// press stays open. The Stop then works as [`Store::stop_call`] with the press time.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn stop_session(
        &self,
        (source, stream_key): (SourceKind, &str),
        pressed_at: Timestamp,
        version: &PipelineVersion,
    ) -> Result<SessionStop> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let Some(row) = row::held_at(&mut transaction, (source, stream_key), pressed_at).await?
        else {
            return Ok(SessionStop::NoCall);
        };
        // Taken after the lock: a line committed while the Stop waited is said before it.
        let now = clock::now_after_wait(&mut transaction).await?;
        let at = stop::stop_time(&row, pressed_at, now)?;
        let record =
            stop::stop_with_next(&mut transaction, &row, at, version, self.call_limits).await?;
        transaction.commit().await?;
        Ok(SessionStop::Stopped(record))
    }

    /// Ends every open call whose newest line is older than the idle timeout
    /// (`CallLimits::idle_timeout`), both by the line's own time and by the time the server
    /// received it, while the server's [`LineIntake`] has been open that long too
    /// ([`IntakeOpen::ThisSweep`] opens it at this sweep's own time). A Stop does not stop the
    /// clock: a stopped call's heartbeats keep arriving. Times are on the database clock.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn end_idle_calls(
        &self,
        version: &PipelineVersion,
        intake: IntakeOpen,
    ) -> Result<IdleSweep> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let at = clock::now(&mut transaction).await?;
        let server_intake = LineIntake::OpenSince {
            since: match intake {
                IntakeOpen::ThisSweep => at,
                IntakeOpen::Since(since) => since,
            },
        };
        let mut ended_count: u64 = 0;
        let mut refused_settles = Vec::new();
        for open in row::open(&mut transaction).await? {
            let event = CallEvent::IdleChecked {
                at,
                last_received_at: open.last_received_at,
                intake: server_intake,
            };
            let current = split::split_next_meeting(
                &mut transaction,
                &open.row,
                open.row.call()?,
                version,
                self.call_limits,
            )
            .await?;
            let moved = row::apply(
                &mut transaction,
                &open.row,
                &current,
                &event,
                None,
                version,
                self.call_limits,
            )
            .await?;
            // A refusal is a call heard lately, or an intake opened lately (a recovery); the call
            // stays as it is.
            if let Ok(ended @ Call::Ended { .. }) = moved {
                ended_count += 1;
                let settled = settle::settle_idle_end(
                    &mut transaction,
                    &open.row,
                    ended,
                    version,
                    self.call_limits,
                )
                .await?;
                refused_settles.extend(settled.refused);
            }
        }
        transaction.commit().await?;
        Ok(IdleSweep {
            swept_at: at,
            ended_count,
            refused_settles,
        })
    }

    /// Calls that have not ended, newest first.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn live_calls(&self) -> Result<Vec<CallRecord>> {
        let mut connection = self.pool.acquire().await?;
        read::live(&mut connection).await
    }

    /// The `limit` newest calls, 1 to 100, with how far each one's note got.
    ///
    /// # Errors
    /// [`Error::Invalid`] for a limit outside 1 to 100, [`Error::Database`] or a stored-value
    /// error.
    pub async fn recent_calls(&self, limit: u32) -> Result<Vec<RecentCall>> {
        let mut connection = self.pool.acquire().await?;
        read::recent(&mut connection, limit).await
    }

    /// Every transition of one call, oldest first.
    ///
    /// # Errors
    /// [`Error::CallNotFound`], [`Error::Database`] or a stored-value error.
    pub async fn call_transitions(&self, id: CallId) -> Result<Vec<CallTransitionRecord>> {
        let mut connection = self.pool.acquire().await?;
        read::transitions(&mut connection, id).await
    }
}

pub(crate) async fn lock(connection: &mut PgConnection) -> Result<()> {
    sqlx::query!("SELECT pg_advisory_xact_lock($1)", CALL_BOOK_LOCK)
        .execute(connection)
        .await?;
    Ok(())
}
