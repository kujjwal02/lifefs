//! Re-extractions recorded in `extraction_reruns_due`: meetings whose newest complete run kept
//! no hash of the transcript it read (the transcript-hash migration), and transcript-only notes
//! once the owner sets a model provider. Each is queued as the meeting's extract job on its
//! current revision, so the run goes through the job chain like any other.

use lifefs_core::{ClosedSet as _, JobEvent, JobKind, JobState, MeetingId};
use sqlx::PgConnection;
use uuid::Uuid;

use super::chain::{is_held, lock_meeting, queue_on};
use crate::jobs::row::{ErrorNote, JobRow, apply};
use crate::jobs::select_jobs;
use crate::{Result, Store, clock};

/// What the drain did with one due meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RerunStep {
    /// The extract job is queued on the current revision.
    Queued,
    /// Nothing to queue: the meeting is deleted, its current revision has no kept transcript
    /// (its chain extracts when transcribe keeps one), its extract job is already pending, or it
    /// failed and waits for a person's retry.
    Settled,
    /// A person's cancel holds the meeting. The row stays for a later sweep.
    Held,
    /// The extract job, or a reprocess that runs extraction, runs now and may have read the
    /// settings from before the save. The row stays, so a later sweep queues it again once the
    /// run ends.
    Running,
}

impl Store {
    /// Queues the extract job of every transcript-only note: each meeting not deleted whose
    /// current revision has a kept transcript, no complete or `empty` extraction of that
    /// transcript, and an extract job that succeeded on that revision, as one that ran with no
    /// model does. An `empty` extraction found no spoken line, so another run finds none either. A failed
    /// job waits for the owner's retry instead. Each meeting is recorded as due first, so a held
    /// meeting stays due for the pipeline sweep. Returns how many jobs it queued.
    /// Behaviour from meeting-capture `crates/jobs/src/lib.rs:556-569` and
    /// `crates/pipeline/src/lib.rs:188-195` at 9ea7e3a.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Transition`] for a job row the job
    /// lifecycle refuses.
    pub async fn queue_transcript_only_notes(&self) -> Result<u64> {
        let recorded = sqlx::query_scalar!(
            "INSERT INTO extraction_reruns_due (meeting_id)
             SELECT m.id
             FROM meetings m
             JOIN meeting_transcripts t
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision
                  AND t.verdict = 'kept'
             JOIN jobs j
               ON j.meeting_id = m.id AND j.kind = $1 AND j.state = $2
                  AND j.input_revision = m.input_revision
             WHERE NOT EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
               AND NOT EXISTS (SELECT 1 FROM extractions e
                               WHERE e.meeting_id = m.id
                                 AND e.status IN ('complete', 'empty')
                                 AND e.transcript_sha256 = t.transcript_sha256)
             ON CONFLICT DO NOTHING
             RETURNING meeting_id",
            JobKind::Extract.as_str(),
            JobState::Succeeded.as_str(),
        )
        .fetch_all(&self.pool)
        .await?;
        self.queue_reruns(recorded).await
    }

    /// Queues the extract job of up to `limit` meetings in `extraction_reruns_due` and removes
    /// each one it settled. A held meeting stays due. Returns how many jobs it queued.
    ///
    /// # Errors
    /// [`crate::Error::Database`], or [`crate::Error::Transition`] for a job row the job
    /// lifecycle refuses.
    pub async fn queue_due_extraction_reruns(&self, limit: u32) -> Result<u64> {
        let due = sqlx::query_scalar!(
            "SELECT meeting_id FROM extraction_reruns_due
             ORDER BY recorded_at, meeting_id LIMIT $1",
            i64::from(limit),
        )
        .fetch_all(&self.pool)
        .await?;
        self.queue_reruns(due).await
    }

    /// Queues the extract job of each due meeting in `due` and removes each one it settled.
    async fn queue_reruns(&self, due: Vec<Uuid>) -> Result<u64> {
        let mut queued = 0;
        for meeting in due {
            let mut transaction = self.pool.begin().await?;
            let step = rerun_step(&mut transaction, MeetingId::from_uuid(meeting)).await?;
            match step {
                RerunStep::Queued | RerunStep::Settled => {
                    remove_due(&mut transaction, meeting).await?;
                }
                RerunStep::Held | RerunStep::Running => {}
            }
            transaction.commit().await?;
            if step == RerunStep::Queued {
                queued += 1;
            }
        }
        Ok(queued)
    }
}

async fn rerun_step(connection: &mut PgConnection, meeting: MeetingId) -> Result<RerunStep> {
    let current = lock_meeting(&mut *connection, meeting).await?;
    let is_settled = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM meeting_deletions WHERE meeting_id = $1)
              OR NOT EXISTS (SELECT 1 FROM meeting_transcripts
                             WHERE meeting_id = $1 AND input_revision = $2
                               AND verdict = 'kept') AS "is_settled!""#,
        meeting.as_uuid(),
        current.as_i64(),
    )
    .fetch_one(&mut *connection)
    .await?;
    if is_settled {
        return Ok(RerunStep::Settled);
    }
    if is_held(&mut *connection, meeting).await? {
        return Ok(RerunStep::Held);
    }
    if is_reprocessing(&mut *connection, meeting).await? {
        // A job queued now would fail that run at its last check, after its model call.
        return Ok(RerunStep::Running);
    }
    let row: Option<JobRow> = select_jobs!(
        "WHERE meeting_id = $1 AND kind = $2 FOR UPDATE",
        meeting.as_uuid(),
        JobKind::Extract.as_str(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        // An extraction made by `lifefs reprocess` or before jobs existed has no job row.
        queue_on(&mut *connection, meeting, JobKind::Extract, current).await?;
        return Ok(RerunStep::Queued);
    };
    if row.input_revision != current.as_i64() {
        // The chain on the current revision reaches extract after the calendar match.
        return Ok(RerunStep::Settled);
    }
    Ok(match row.progress()?.state.kind() {
        JobState::Succeeded => {
            let now = clock::now(&mut *connection).await?;
            apply(
                &mut *connection,
                &row,
                &JobEvent::OutputStale,
                now,
                ErrorNote::Clear,
            )
            .await?;
            RerunStep::Queued
        }
        JobState::Leased => RerunStep::Running,
        JobState::Queued | JobState::WaitingRetry | JobState::Failed => RerunStep::Settled,
        JobState::Cancelled => RerunStep::Held,
    })
}

/// A reprocess claim on the meeting that has not lapsed. Read under the meeting lock, which the
/// claim is also taken under.
async fn is_reprocessing(connection: &mut PgConnection, meeting: MeetingId) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM meeting_reprocess_runs
                          WHERE meeting_id = $1 AND leased_until >= now()) AS "is_reprocessing!""#,
        meeting.as_uuid(),
    )
    .fetch_one(connection)
    .await?)
}

async fn remove_due(connection: &mut PgConnection, meeting: Uuid) -> Result<()> {
    sqlx::query!(
        "DELETE FROM extraction_reruns_due WHERE meeting_id = $1",
        meeting
    )
    .execute(connection)
    .await?;
    Ok(())
}
