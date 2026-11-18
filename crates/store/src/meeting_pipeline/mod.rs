//! The meeting pipeline's inputs and job chain. A meeting's input is a set of observation ids
//! per revision ([`Store::submit_input`]). A new set supersedes every job on an older revision:
//! the transcribe job starts over at once, and each later job starts over when the step before
//! it succeeds on the new revision ([`Store::advance`]).
//!
//! The store still does not know the step order (decision 33): the caller names the next step.

mod notes;
mod records;

use lifefs_core::{
    ClosedSet, InputRevision, JobEvent, JobKind, JobProgress, JobState, MeetingId, ObservationId,
    SourceKind,
};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::jobs::row::{ErrorNote, JobRow, apply};
use crate::jobs::select_jobs;
use crate::{Error, Result, Store, clock};

pub use notes::{NewNoteWrite, NoteState, NoteStatus, NoteWriteOutcome, StoredNoteProjection};
pub use records::{
    CalendarMatchRecord, NewTranscript, NoMatchReason, StoredTranscript, TranscriptVerdict,
};

/// Whether a submission of the set the meeting already has opens a new revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resubmit {
    /// The same set again is a no-op. Intake uses this.
    WhenChanged,
    /// The same set gets a new revision, so every step runs again on it.
    Always,
}

/// What a submission did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submission {
    /// The set equals the current input; nothing changed.
    Unchanged(InputRevision),
    /// A new revision; the transcribe job is queued on it.
    Revised(InputRevision),
}

/// What [`Store::advance`] does when the next step's job already finished on this revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenDone {
    Leave,
    /// Open a new revision with the same observations, so the chain runs again.
    Rerun,
}

/// What [`Store::advance`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    Queued,
    /// The next job is already queued, leased or waiting on this revision.
    AlreadyPending,
    /// The next job finished on this revision and the caller asked to leave it.
    AlreadyDone,
    /// A person cancelled the next job.
    Cancelled,
    /// The meeting moved to a newer revision; this chain is stale.
    Superseded,
    /// A new revision was opened over the same observations.
    Rerun(InputRevision),
}

/// One observation of a meeting's input, in transcript order.
#[derive(Debug, Clone)]
pub struct InputObservation {
    pub id: ObservationId,
    pub source_kind: SourceKind,
    pub raw: Vec<u8>,
}

impl Store {
    /// Records `observations` as the meeting's input and queues the transcribe job on it. A set
    /// that differs from the current one gets the next revision, and every job on an older
    /// revision is superseded. The order of `observations` does not matter.
    ///
    /// # Errors
    /// [`Error::Invalid`] for an empty set, [`Error::MeetingNotFound`], or [`Error::Database`].
    pub async fn submit_input(
        &self,
        meeting: MeetingId,
        observations: &[ObservationId],
        resubmit: Resubmit,
    ) -> Result<Submission> {
        let mut ids: Vec<Uuid> = observations.iter().map(|id| id.as_uuid()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Err(Error::Invalid {
                field: "observations",
                reason: "a meeting input needs at least one observation",
            });
        }
        let mut transaction = self.pool.begin().await?;
        let submission = submit(&mut transaction, meeting, Some(&ids), resubmit).await?;
        transaction.commit().await?;
        Ok(submission)
    }

    /// The meeting's current input revision.
    ///
    /// # Errors
    /// [`Error::MeetingNotFound`] or [`Error::Database`].
    pub async fn current_revision(&self, meeting: MeetingId) -> Result<InputRevision> {
        let revision = sqlx::query_scalar!(
            "SELECT input_revision FROM meetings WHERE id = $1",
            meeting.as_uuid()
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or(Error::MeetingNotFound(meeting))?;
        Ok(InputRevision::from_i64(revision))
    }

    /// The observations of one input revision, in the order the parsers read them: by
    /// `observed_at`, then by external id with shorter ids first, so `s:9` comes before `s:10`.
    ///
    /// # Errors
    /// [`Error::Invalid`] when the revision has no input, or [`Error::Database`].
    pub async fn input_observations(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
    ) -> Result<Vec<InputObservation>> {
        let rows = sqlx::query!(
            r#"SELECT observations.id, observations.source_kind, observations.raw
               FROM meeting_inputs
               CROSS JOIN LATERAL unnest(meeting_inputs.observation_ids) AS input(id)
               JOIN observations ON observations.id = input.id
               WHERE meeting_inputs.meeting_id = $1 AND meeting_inputs.input_revision = $2
               ORDER BY observations.observed_at, length(observations.external_id),
                        observations.external_id"#,
            meeting.as_uuid(),
            revision.as_i64(),
        )
        .fetch_all(&self.pool)
        .await?;
        if rows.is_empty() {
            return Err(Error::Invalid {
                field: "input_revision",
                reason: "the meeting has no input at this revision",
            });
        }
        rows.into_iter()
            .map(|row| {
                Ok(InputObservation {
                    id: ObservationId::from_uuid(row.id),
                    source_kind: row.source_kind.parse()?,
                    raw: row.raw,
                })
            })
            .collect()
    }

    /// Queues `next` on `revision` after a step succeeded. A job on an older revision starts
    /// over; a job that finished on this revision is left or rerun as `when_done` says.
    ///
    /// # Errors
    /// [`Error::MeetingNotFound`], [`Error::Transition`] or [`Error::Database`].
    pub async fn advance(
        &self,
        meeting: MeetingId,
        next: JobKind,
        revision: InputRevision,
        when_done: WhenDone,
    ) -> Result<Advance> {
        let mut transaction = self.pool.begin().await?;
        let current = lock_meeting(&mut transaction, meeting).await?;
        if current != revision {
            transaction.commit().await?;
            return Ok(Advance::Superseded);
        }
        let advance = match queue_on(&mut transaction, meeting, next, revision).await? {
            Queue::Queued => Advance::Queued,
            Queue::Pending => Advance::AlreadyPending,
            Queue::Cancelled => Advance::Cancelled,
            Queue::Done => match when_done {
                WhenDone::Leave => Advance::AlreadyDone,
                WhenDone::Rerun => {
                    match submit(&mut transaction, meeting, None, Resubmit::Always).await? {
                        Submission::Revised(revision) | Submission::Unchanged(revision) => {
                            Advance::Rerun(revision)
                        }
                    }
                }
            },
        };
        transaction.commit().await?;
        Ok(advance)
    }

    /// Jobs of the meeting that are queued, leased or waiting, on any revision.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn pending_job_count(&self, meeting: MeetingId) -> Result<u64> {
        let count = sqlx::query_scalar!(
            r#"SELECT count(*) AS "count!" FROM jobs
               WHERE meeting_id = $1 AND state IN ('queued', 'leased', 'waiting_retry')"#,
            meeting.as_uuid(),
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Meetings whose `step` job ended in one of `step_states` on the current revision while
    /// `next` is missing or on an older revision: a chain a crash broke between the two writes.
    /// A too-short transcript has no next step and is skipped. At most `limit`.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn broken_chains(
        &self,
        step: JobKind,
        step_states: &[JobState],
        next: JobKind,
        limit: u32,
    ) -> Result<Vec<(MeetingId, InputRevision)>> {
        let states: Vec<&str> = step_states.iter().map(|state| state.as_str()).collect();
        let rows = sqlx::query!(
            r#"SELECT meetings.id, meetings.input_revision
               FROM meetings
               JOIN jobs AS done ON done.meeting_id = meetings.id
                AND done.kind = $1 AND done.state = ANY($2)
                AND done.input_revision = meetings.input_revision
               LEFT JOIN jobs AS next ON next.meeting_id = meetings.id AND next.kind = $3
               WHERE (next.id IS NULL OR next.input_revision < meetings.input_revision)
                 AND NOT EXISTS (
                   SELECT 1 FROM meeting_transcripts AS transcript
                   WHERE transcript.meeting_id = meetings.id
                     AND transcript.input_revision = meetings.input_revision
                     AND transcript.verdict = 'too_short')
               ORDER BY meetings.id
               LIMIT $4"#,
            step.as_str(),
            &states as &[&str],
            next.as_str(),
            i64::from(limit),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    MeetingId::from_uuid(row.id),
                    InputRevision::from_i64(row.input_revision),
                )
            })
            .collect())
    }
}

/// Locks the meeting row so two submissions or advances of one meeting run one after the
/// other, and returns its current revision.
async fn lock_meeting(connection: &mut PgConnection, meeting: MeetingId) -> Result<InputRevision> {
    let revision = sqlx::query_scalar!(
        "SELECT input_revision FROM meetings WHERE id = $1 FOR UPDATE",
        meeting.as_uuid()
    )
    .fetch_optional(connection)
    .await?
    .ok_or(Error::MeetingNotFound(meeting))?;
    Ok(InputRevision::from_i64(revision))
}

/// `ids` `None` resubmits the current set.
async fn submit(
    connection: &mut PgConnection,
    meeting: MeetingId,
    ids: Option<&[Uuid]>,
    resubmit: Resubmit,
) -> Result<Submission> {
    let current = lock_meeting(connection, meeting).await?;
    let latest = sqlx::query!(
        "SELECT input_revision, observation_ids FROM meeting_inputs
         WHERE meeting_id = $1 ORDER BY input_revision DESC LIMIT 1",
        meeting.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let ids: Vec<Uuid> = match (ids, &latest) {
        (Some(ids), _) => ids.to_vec(),
        (None, Some(latest)) => latest.observation_ids.clone(),
        (None, None) => {
            return Err(Error::Invalid {
                field: "observations",
                reason: "the meeting has no input to run again",
            });
        }
    };
    let is_same_set = latest
        .as_ref()
        .is_some_and(|latest| latest.observation_ids == ids);
    if is_same_set && resubmit == Resubmit::WhenChanged {
        return Ok(Submission::Unchanged(current));
    }
    let highest_job_revision = sqlx::query_scalar!(
        "SELECT max(input_revision) FROM jobs WHERE meeting_id = $1",
        meeting.as_uuid(),
    )
    .fetch_one(&mut *connection)
    .await?;
    // A meeting's first input keeps the revision the meeting was made with; later ones go past
    // every revision a job has seen, so `InputRevised` always moves forward.
    let is_first_run = latest.is_none() && highest_job_revision.is_none();
    let revision = if is_first_run {
        current
    } else {
        let highest = highest_job_revision
            .unwrap_or(0)
            .max(current.as_i64())
            .max(latest.as_ref().map_or(0, |latest| latest.input_revision));
        InputRevision::from_i64(highest + 1)
    };
    sqlx::query!(
        "INSERT INTO meeting_inputs (meeting_id, input_revision, observation_ids)
         VALUES ($1, $2, $3)",
        meeting.as_uuid(),
        revision.as_i64(),
        &ids,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "UPDATE meetings SET input_revision = $2 WHERE id = $1",
        meeting.as_uuid(),
        revision.as_i64(),
    )
    .execute(&mut *connection)
    .await?;
    queue_on(connection, meeting, JobKind::Transcribe, revision).await?;
    Ok(Submission::Revised(revision))
}

enum Queue {
    Queued,
    Pending,
    Done,
    Cancelled,
}

/// Puts the meeting's `kind` job on `revision`: adds it, or moves an older one forward.
async fn queue_on(
    connection: &mut PgConnection,
    meeting: MeetingId,
    kind: JobKind,
    revision: InputRevision,
) -> Result<Queue> {
    let row: Option<JobRow> = select_jobs!(
        "WHERE meeting_id = $1 AND kind = $2 FOR UPDATE",
        meeting.as_uuid(),
        kind.as_str(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(row) = row else {
        let progress = JobProgress::queued(revision);
        sqlx::query!(
            "INSERT INTO jobs (meeting_id, kind, state, input_revision) VALUES ($1, $2, 'queued', $3)",
            meeting.as_uuid(),
            kind.as_str(),
            progress.input_revision.as_i64(),
        )
        .execute(&mut *connection)
        .await?;
        return Ok(Queue::Queued);
    };
    let progress = row.progress()?;
    if progress.input_revision < revision {
        if progress.state.kind() == JobState::Cancelled {
            return Ok(Queue::Cancelled);
        }
        let now = clock::now(&mut *connection).await?;
        let event = JobEvent::InputRevised { revision };
        apply(&mut *connection, &row, &event, now, ErrorNote::Clear).await?;
        return Ok(Queue::Queued);
    }
    Ok(match progress.state.kind() {
        JobState::Queued | JobState::Leased | JobState::WaitingRetry => Queue::Pending,
        JobState::Succeeded | JobState::Failed => Queue::Done,
        JobState::Cancelled => Queue::Cancelled,
    })
}
