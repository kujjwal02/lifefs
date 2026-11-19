//! The call book: each Meet or huddle observation finds or opens its call, and `core::call::step`
//! moves it, in the transaction that stores the observation. A call that ends gets a meeting, the
//! frozen set of its line ids, and a queued `Transcribe` job. A server restart ends no call; the
//! idle sweep ends calls that got no line for `IDLE_CALL_END`.
//!
//! Every write takes one transaction-level advisory lock, so two lines of one new session cannot
//! open two calls. Call traffic is a few lines a second, so one lock costs nothing.

mod book;
mod end;
mod read;
mod row;
mod sessions;

use jiff::Timestamp;
use lifefs_core::{
    Call, CallEvent, CallEventKind, CallId, CallSignal, CallState, ObservationId, PipelineVersion,
    SourceEndReason, SourceKind,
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
    /// The stream key of the session that sent the call's newest line: the Meet tab session or
    /// the huddle id. A stop for the call goes to this session.
    pub session_id: String,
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
    ) -> Result<ObservationWrite> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let written = put_in(&mut transaction, new).await?;
        if let ObservationWrite::Inserted(observation) = written {
            let arrival = book::Arrival {
                new,
                intake,
                observation,
                version,
            };
            book::route(&mut transaction, &arrival).await?;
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

    /// Ends every open call whose newest line is older than `IDLE_CALL_END`, both by the line's
    /// own time and by the time the server received it, on the database clock. A line received
    /// before `server_started_at` counts as received then, so a restart never ends a call whose
    /// lines waited in an outbox. Returns how many ended.
    ///
    /// # Errors
    /// [`Error::Database`] or a stored-value error.
    pub async fn end_idle_calls(
        &self,
        version: &PipelineVersion,
        server_started_at: Timestamp,
    ) -> Result<u64> {
        let mut transaction = self.pool.begin().await?;
        lock(&mut transaction).await?;
        let at = clock::now(&mut transaction).await?;
        let mut ended: u64 = 0;
        for open in row::open(&mut transaction).await? {
            let event = CallEvent::IdleChecked {
                at,
                last_received_at: open.last_received_at.max(server_started_at),
            };
            let current = open.row.call()?;
            let moved =
                row::apply(&mut transaction, &open.row, &current, &event, None, version).await?;
            // A refusal is a call heard lately; it stays as it is.
            if let Ok(Call::Ended { .. }) = moved {
                ended += 1;
            }
        }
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
        // Each read takes its own pooled connection, so they cost one round trip together.
        let (notes, (files, failed_jobs)) = tokio::try_join!(
            self.note_states(&meetings),
            self.note_files_and_failed_jobs(&meetings),
        )?;
        Ok(read::with_notes(calls, &notes, &files, &failed_jobs))
    }

    /// The note file and the newest failed or cancelled job of each of `meetings`, for the tray's rows.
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
        .fetch_all(&self.pool);
        let failed = sqlx::query!(
            r#"SELECT DISTINCT ON (meeting_id) meeting_id, id
               FROM jobs WHERE meeting_id = ANY($1) AND state IN ('failed', 'cancelled')
               ORDER BY meeting_id, updated_at DESC, id DESC"#,
            &ids,
        )
        .fetch_all(&self.pool);
        let (files, failed) = tokio::try_join!(files, failed)?;
        let files = files
            .into_iter()
            .map(|row| {
                (
                    lifefs_core::MeetingId::from_uuid(row.meeting_id),
                    row.note_path,
                )
            })
            .collect();
        let failed = failed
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
