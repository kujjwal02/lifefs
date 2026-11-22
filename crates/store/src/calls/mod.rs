//! The call book: each Meet or huddle observation finds or opens its call, and `core::call::step`
//! moves it, in the transaction that stores the observation. A call that ends gets a meeting, the
//! frozen set of its line ids, and a queued `Transcribe` job. A server restart ends no call; the
//! idle sweep ends calls that got no line for the idle timeout while the server could store lines.
//!
//! Every write takes one transaction-level advisory lock, so two lines of one new session cannot
//! open two calls. Call traffic is a few lines a second, so one lock costs nothing.

mod book;
mod end;
mod join;
pub(crate) mod read;
mod row;
mod sessions;
mod settle;
mod split;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEvent, CallEventKind, CallId, CallLine, CallState, CallTransitionError, LineIntake,
    ObservationId, PipelineVersion, SourceKind,
};
use sqlx::PgConnection;

use crate::observations::put_in;
use crate::{Error, NewObservation, ObservationWrite, Result, Store, clock};

pub use read::{NoteProgress, RecentCall};

/// The lock every call book write holds. Any constant works; this one spells "call" in ASCII.
const CALL_BOOK_LOCK: i64 = 0x6361_6c6c;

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
    /// call, in one transaction. `book.rs` says which call a line joins.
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
        let written = put_in(&mut transaction, new).await?;
        let (refused_settle, joined_call) = match written {
            ObservationWrite::Inserted(observation) => {
                let arrival = book::Arrival {
                    new,
                    intake,
                    observation,
                    version,
                    limits: self.call_limits,
                };
                let session = (new.source_kind, new.stream_key.as_str());
                let linked_before = row::linked_call(&mut transaction, session).await?;
                let refused = book::route(&mut transaction, &arrival).await?;
                let linked_after = row::linked_call(&mut transaction, session).await?;
                if let (CallLine::Titled { title }, Some(call)) = (&intake.line, linked_after) {
                    end::title_untitled(&mut transaction, call, title).await?;
                }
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

    /// The tray's Stop: ends an open call with `user_stopped` and queues its first job. Each
    /// session with no deliberate end of its own takes the stop as its end, so its lines before
    /// it hears of the stop open no new call (decision 55). The record is the ended call with
    /// the sessions attached at the stop, so the caller can tell each of them to stop.
    ///
    /// # Errors
    /// [`Error::CallNotFound`], or [`Error::CallTransition`] when the call has already ended.
    pub async fn stop_call(&self, id: CallId, version: &PipelineVersion) -> Result<CallRecord> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let row = row::by_id(&mut transaction, id)
            .await?
            .ok_or(Error::CallNotFound(id))?;
        let at = clock::now(&mut transaction).await?;
        let current = split::split_next_meeting(
            &mut transaction,
            &row,
            row.call()?,
            version,
            self.call_limits,
        )
        .await?;
        row::apply(
            &mut transaction,
            &row,
            &current,
            &CallEvent::UserStopped { at },
            None,
            version,
            self.call_limits,
        )
        .await??;
        // Read before the sessions take the stop: their move ends their attachment, and the
        // caller relays the Stop to the sessions the call held.
        let record = read::record(&mut transaction, id).await?;
        let source = row.source_kind.parse::<SourceKind>()?;
        sessions::stop_sessions(&mut transaction, id, source, at).await?;
        transaction.commit().await?;
        Ok(record)
    }

    /// Ends every open call whose newest line is older than the idle timeout (`CallLimits::idle_timeout`), both by the line's
    /// own time and by the time the server received it, while the server's [`LineIntake`] has
    /// been open that long too ([`IntakeOpen::ThisSweep`] opens it at this sweep's own time). A
    /// Stop does not stop the clock: a stopped call's heartbeats keep arriving. Times are on the
    /// database clock.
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
