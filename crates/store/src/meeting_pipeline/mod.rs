//! The meeting pipeline's inputs and job chain. A meeting's input is a set of observation ids
//! per revision ([`Store::submit_input`]). A new set supersedes every job on an older revision:
//! the transcribe job starts over at once, and each later job starts over when the step before
//! it succeeds on the new revision ([`Store::advance`]).
//!
//! A cancel holds the meeting: while a job is cancelled and no chain runs, a new set is stored
//! as a revision but queues nothing ([`Submission::Held`]). The person's retry
//! ([`Store::retry_job`]) restarts the chain, on the newest revision when input arrived meanwhile.
//!
//! The store still does not know the step order (decision 33): the caller names the next step.

mod chain;
mod extraction_reruns;
mod guard;
mod mc_imported;
mod notes;
mod records;
mod rerender;

use lifefs_core::{
    ClosedSet, InputRevision, JobKind, JobState, MeetingId, ObservationId, SourceKind,
};
use uuid::Uuid;

use crate::{Error, Result, Store};

use chain::{Queue, cancel, is_held, lock_meeting, queue_on, retry, submit};
pub(crate) use chain::{cancel_active_jobs, submit_input_in};
pub(crate) use rerender::{rerender_note_in, rerender_note_of_call_in};

pub use guard::MeetingHold;
pub use mc_imported::{ImportedNoteSource, InputOrigin};
pub use notes::{NewNoteWrite, NoteState, NoteStatus, NoteWriteOutcome, StoredNoteProjection};
pub use records::{
    CalendarMatchRecord, NewTranscript, NoMatchReason, StoredTranscript, TranscriptVerdict,
    UnreadableProbe,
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
    /// A new revision, stored, but the meeting is held: a person cancelled one of its jobs and
    /// no chain runs. Nothing is queued until they retry.
    Held(InputRevision),
}

/// What a step of a meeting runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepTarget {
    /// The meeting's current input revision.
    Current(InputRevision),
    /// The owner deleted the meeting. No step runs.
    Deleted,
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
    /// The meeting is held: a person cancelled its chain and has not retried. Nothing is queued.
    Cancelled,
    /// The meeting moved to a newer revision; this chain is stale.
    Superseded,
    /// A new revision was opened over the same observations.
    Rerun(InputRevision),
}

/// What a person's retry moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryChange {
    /// The job the person retried.
    pub asked: crate::JobChange,
    /// Every other job the release of a hold queued again, in id order.
    pub released: Vec<crate::JobChange>,
}

/// One observation of a meeting's input, in transcript order.
#[derive(Debug, Clone)]
pub struct InputObservation {
    pub id: ObservationId,
    pub source_kind: SourceKind,
    pub raw: Vec<u8>,
}

/// One link of the job chain: `next` follows `step` when `step` ends in one of `step_states`.
pub struct ChainLink<'states> {
    pub step: JobKind,
    pub step_states: &'states [JobState],
    pub next: JobKind,
    pub scope: ChainScope,
}

/// The meetings a chain link holds for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainScope {
    EveryMeeting,
    /// The revisions whose transcript merged call audio. The echo pass judges mic lines, which
    /// only call audio brings, and a transcript from before the echo pass, such as an mc
    /// import's, records no audio, so its missing echo job is no broken chain.
    MergedCallAudio,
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
        let ids: Vec<Uuid> = observations.iter().map(|id| id.as_uuid()).collect();
        let mut transaction = self.pool.begin().await?;
        let submission = submit_input_in(&mut transaction, meeting, ids, resubmit).await?;
        transaction.commit().await?;
        Ok(submission)
    }

    /// What a step of `meeting` runs on: the current input revision, or nothing when the owner
    /// deleted the meeting. A step that starts after a delete must not reach the model or the
    /// notes folder.
    ///
    /// # Errors
    /// [`Error::MeetingNotFound`] or [`Error::Database`].
    pub async fn step_target(&self, meeting: MeetingId) -> Result<StepTarget> {
        let row = sqlx::query!(
            r#"SELECT m.input_revision,
                    EXISTS (SELECT 1 FROM meeting_deletions d WHERE d.meeting_id = m.id)
                      AS "is_deleted!"
             FROM meetings m WHERE m.id = $1"#,
            meeting.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or(Error::MeetingNotFound(meeting))?;
        if row.is_deleted {
            return Ok(StepTarget::Deleted);
        }
        Ok(StepTarget::Current(InputRevision::from_i64(
            row.input_revision,
        )))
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
        let mut connection = self.pool.acquire().await?;
        let observations = input_observations_in(&mut connection, meeting, revision).await?;
        if observations.is_empty() {
            return Err(Error::Invalid {
                field: "input_revision",
                reason: "the meeting has no input at this revision",
            });
        }
        Ok(observations)
    }

    /// Queues `next` on `revision` after a step succeeded. A job on an older revision starts
    /// over; a job that finished on this revision is left or rerun as `when_done` says. A held
    /// meeting queues nothing: a step that finishes after its job was cancelled reaches here
    /// before its worker learns of the cancel, and only a person's retry moves the chain on.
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
        // Under the meeting lock, so a cancel commits wholly before or after this check: before,
        // the hold is seen; after, the cancel cancels the job queued here.
        if is_held(&mut transaction, meeting).await? {
            transaction.commit().await?;
            return Ok(Advance::Cancelled);
        }
        let advance = match queue_on(&mut transaction, meeting, next, revision).await? {
            Queue::Queued => Advance::Queued,
            Queue::Pending => Advance::AlreadyPending,
            Queue::Cancelled => Advance::Cancelled,
            Queue::Done => match when_done {
                WhenDone::Leave => Advance::AlreadyDone,
                WhenDone::Rerun => {
                    match submit(&mut transaction, meeting, None, Resubmit::Always).await? {
                        Submission::Revised(revision)
                        | Submission::Unchanged(revision)
                        | Submission::Held(revision) => Advance::Rerun(revision),
                    }
                }
            },
        };
        transaction.commit().await?;
        Ok(advance)
    }

    /// A person's cancel of a job, which holds its meeting (decision 53): the job and every
    /// active job of the meeting are cancelled, and new input waits for a person's retry.
    ///
    /// # Errors
    /// [`Error::JobNotFound`], [`Error::Transition`] when the job has already succeeded or been
    /// cancelled, or [`Error::Database`].
    pub async fn cancel_job(&self, job: lifefs_core::JobId) -> Result<crate::JobChange> {
        let mut transaction = self.pool.begin().await?;
        let change = cancel(&mut transaction, job).await?;
        transaction.commit().await?;
        Ok(change)
    }

    /// A person's retry of a failed or cancelled job. The retry of a cancelled job releases its
    /// meeting's hold: when input arrived during the hold, the chain restarts on the newest
    /// revision from its first step, and the cancelled jobs move when the chain reaches them;
    /// otherwise every cancelled job on the held revision is queued again.
    ///
    /// # Errors
    /// [`Error::JobNotFound`], [`Error::Transition`] when the job is not failed or cancelled, or
    /// [`Error::Database`].
    pub async fn retry_job(&self, job: lifefs_core::JobId) -> Result<RetryChange> {
        let mut transaction = self.pool.begin().await?;
        let change = retry(&mut transaction, job).await?;
        transaction.commit().await?;
        Ok(change)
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
    /// A too-short transcript has no next step and is skipped. A cancelled `next` on an older
    /// revision is repaired: only a person's retry starts a chain on a held meeting, so the
    /// chain that reached `next` is one they started. At most `limit`.
    ///
    /// # Errors
    /// [`Error::Database`].
    pub async fn broken_chains(
        &self,
        link: &ChainLink<'_>,
        limit: u32,
    ) -> Result<Vec<(MeetingId, InputRevision)>> {
        let states: Vec<&str> = link
            .step_states
            .iter()
            .map(|state| state.as_str())
            .collect();
        let needs_call_audio = match link.scope {
            ChainScope::EveryMeeting => false,
            ChainScope::MergedCallAudio => true,
        };
        let rows = sqlx::query!(
            r#"SELECT meetings.id, meetings.input_revision
               FROM meetings
               JOIN jobs AS done ON done.meeting_id = meetings.id
                AND done.kind = $1 AND done.state = ANY($2)
                AND done.input_revision = meetings.input_revision
               LEFT JOIN jobs AS next ON next.meeting_id = meetings.id AND next.kind = $3
               WHERE (next.id IS NULL OR next.input_revision < meetings.input_revision)
                 AND (NOT $5 OR EXISTS (
                   SELECT 1 FROM meeting_transcript_audio AS audio
                   WHERE audio.meeting_id = meetings.id
                     AND audio.input_revision = meetings.input_revision
                     AND cardinality(audio.observation_ids) > 0))
                 AND NOT EXISTS (
                   SELECT 1 FROM meeting_deletions AS gone WHERE gone.meeting_id = meetings.id)
                 AND NOT EXISTS (
                   SELECT 1 FROM meeting_transcripts AS transcript
                   WHERE transcript.meeting_id = meetings.id
                     AND transcript.input_revision = meetings.input_revision
                     AND transcript.verdict = 'too_short')
               ORDER BY meetings.id
               LIMIT $4"#,
            link.step.as_str(),
            &states as &[&str],
            link.next.as_str(),
            i64::from(limit),
            needs_call_audio,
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

/// The one query for a revision's observations in parser order, shared by the transcribe step
/// and the deploy probe so the two never read bodies in different orders. Empty when the
/// revision has no input.
pub(crate) async fn input_observations_in(
    connection: &mut sqlx::PgConnection,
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
    .fetch_all(connection)
    .await?;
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
