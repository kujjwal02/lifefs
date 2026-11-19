//! The call book: each Meet or huddle observation finds or opens its call, and `core::call::step`
//! moves it, in the transaction that stores the observation. A call that ends gets a meeting, the
//! frozen set of its observation ids, and a queued `Transcribe` job.
//!
//! Every write takes one transaction-level advisory lock, so two lines of one new session cannot
//! open two calls. Call traffic is a few lines a second, so one lock costs nothing.

mod book;
mod end;
mod read;
mod row;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEndReason, CallEvent, CallEventKind, CallId, CallSignal, CallState, ObservationId,
    PipelineVersion, SourceEndReason, SourceKind,
};
use sqlx::PgConnection;

use crate::observations::put_in;
use crate::{Error, NewObservation, ObservationWrite, Result, Store, clock};

pub use read::{NoteProgress, RecentCall};

/// The lock every call book write holds. Any constant works; this one spells "call" in ASCII.
const CALL_BOOK_LOCK: i64 = 0x6361_6c6c;

/// What one source line says about its call. The server reads it from the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallLine {
    /// The first line of a session: a Meet `call_started` or a huddle `started`. `meeting_key`
    /// is the Meet code or the huddle id; a later session with the same key may rejoin.
    Opened {
        meeting_key: String,
        title: Option<String>,
    },
    Heard(CallSignal),
    PauseRequested,
    ResumeRequested,
    SourceEnded(SourceEndReason),
    /// The user pressed the extension's Stop and did not resume within 5 min: the same end as
    /// the tray's Stop.
    UserStopped,
    /// A line that says nothing about the call, such as a kind from a newer extension.
    Unrecognised,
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
    /// The stream key of the session linked last: the Meet tab session or the huddle id. A
    /// stop for the call goes to this session.
    pub session_id: String,
    /// Observations of every session linked to the call.
    pub observation_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTransitionRecord {
    pub at: Timestamp,
    pub from: CallState,
    pub to: CallState,
    pub cause: CallEventKind,
    pub event: CallEvent,
    /// The observation that caused it; `None` for the sweeper, the tray Stop and the restart.
    pub observation: Option<ObservationId>,
}

impl Store {
    /// Stores a Meet or huddle observation and, when it is new, moves its call, in one
    /// transaction. A line the call's state does not take, such as a caption after `left`, is
    /// stored and changes no call.
    ///
    /// # Errors
    /// As [`Store::put_observation`], and [`Error::Database`] when a call write fails.
    pub async fn put_call_observation(
        &self,
        new: &NewObservation,
        intake: &CallIntake,
        version: &PipelineVersion,
    ) -> Result<ObservationWrite> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let written = put_in(&mut transaction, new).await?;
        if let ObservationWrite::Inserted(observation) = written {
            book::route(&mut transaction, new, intake, observation, version).await?;
        }
        transaction.commit().await?;
        Ok(written)
    }

    /// The tray's Stop: ends an open call with `user_stopped` and queues its first job.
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
        row::apply(
            &mut transaction,
            &row,
            &row.call()?,
            &CallEvent::UserStopped { at },
            None,
            version,
        )
        .await??;
        let record = read::record(&mut transaction, id).await?;
        transaction.commit().await?;
        Ok(record)
    }

    /// Ends every open call no source heard for `IDLE_CALL_END`, on the database clock.
    /// Returns how many ended.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn end_idle_calls(&self, version: &PipelineVersion) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let at = clock::now(&mut transaction).await?;
        let ended = end_open(
            &mut transaction,
            None,
            &CallEvent::IdleChecked { at },
            version,
        )
        .await?;
        transaction.commit().await?;
        Ok(ended)
    }

    /// Ends every open call of `source` with `app_restarted`. The server calls it at start for
    /// Meet: a Meet session cannot carry on across a restart, while a huddle reader resumes.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn end_calls_at_restart(
        &self,
        source: SourceKind,
        version: &PipelineVersion,
    ) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let at = clock::now(&mut transaction).await?;
        let event = CallEvent::AppRestarted { at };
        let ended = end_open(&mut transaction, Some(source), &event, version).await?;
        transaction.commit().await?;
        Ok(ended)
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
        let calls = {
            let mut connection = self.pool.acquire().await?;
            read::recent(&mut connection, limit).await?
        };
        let meetings: Vec<_> = calls.iter().filter_map(|(_, meeting)| *meeting).collect();
        let notes = self.note_states(&meetings).await?;
        let (files, failed_jobs) = self.note_files_and_failed_jobs(&meetings).await?;
        Ok(read::with_notes(calls, &notes, &files, &failed_jobs))
    }

    /// The note file and the newest failed job of each of `meetings`, for the tray's rows.
    async fn note_files_and_failed_jobs(
        &self,
        meetings: &[lifefs_core::MeetingId],
    ) -> Result<(
        Vec<(lifefs_core::MeetingId, String)>,
        Vec<(lifefs_core::MeetingId, i64)>,
    )> {
        let ids: Vec<uuid::Uuid> = meetings.iter().map(|meeting| meeting.as_uuid()).collect();
        let files = sqlx::query!(
            "SELECT meeting_id, note_path FROM note_projections WHERE meeting_id = ANY($1)",
            &ids,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| {
            (
                lifefs_core::MeetingId::from_uuid(row.meeting_id),
                row.note_path,
            )
        })
        .collect();
        let failed = sqlx::query!(
            r#"SELECT DISTINCT ON (meeting_id) meeting_id, id
               FROM jobs WHERE meeting_id = ANY($1) AND state = 'failed'
               ORDER BY meeting_id, updated_at DESC, id DESC"#,
            &ids,
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| (lifefs_core::MeetingId::from_uuid(row.meeting_id), row.id))
        .collect();
        Ok((files, failed))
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

async fn lock(connection: &mut PgConnection) -> Result<()> {
    sqlx::query!("SELECT pg_advisory_xact_lock($1)", CALL_BOOK_LOCK)
        .execute(connection)
        .await?;
    Ok(())
}

/// Sends `event` to every open call, of one source or all. A refusal, such as an idle check
/// on a call heard a minute ago, leaves that call as it is.
async fn end_open(
    connection: &mut PgConnection,
    source: Option<SourceKind>,
    event: &CallEvent,
    version: &PipelineVersion,
) -> Result<u64> {
    let rows = row::open(connection, source).await?;
    let mut ended: u64 = 0;
    for call_row in &rows {
        let moved = row::apply(
            connection,
            call_row,
            &call_row.call()?,
            event,
            None,
            version,
        )
        .await?;
        if let Ok(Call::Ended { .. }) = moved {
            ended += 1;
        }
    }
    Ok(ended)
}

/// Whether a call that ended for `reason` opens again when its own session speaks: the app
/// ended it, not the source, so more lines mean the call was still on.
pub(crate) const fn reopens_on_line(reason: CallEndReason) -> bool {
    match reason {
        CallEndReason::Idle | CallEndReason::AppRestarted => true,
        CallEndReason::Left
        | CallEndReason::TabClosed
        | CallEndReason::Kicked
        | CallEndReason::PageUnload
        | CallEndReason::WindowClosed
        | CallEndReason::UserStopped => false,
    }
}
