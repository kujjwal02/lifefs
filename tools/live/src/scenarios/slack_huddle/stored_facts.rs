//! What the database holds for a huddle: its calls, its meeting with the current transcript
//! verdict and note state, the jobs of that revision, and its note file. Ids, states and counts
//! only: the call title and the note path are compared here and never printed.

use std::fmt;
use std::path::PathBuf;

use anyhow::Context as _;
use lifefs_core::{
    Call, CallEndReason, CallId, CallState, ClosedSet as _, InputRevision, JobKind, JobState,
    MeetingId,
};
use lifefs_store::{NoteProgress, TranscriptVerdict};
use sqlx::types::{Json, Uuid};

use super::CHANNEL;
use crate::live::Live;

/// The steps that write a note, in chain order.
pub(super) const CHAIN_KINDS: [JobKind; 4] = [
    JobKind::Transcribe,
    JobKind::MatchCalendar,
    JobKind::Extract,
    JobKind::RenderNote,
];
/// The store's most; a run's database holds a handful of calls.
const RECENT_CALL_LIMIT: u32 = 100;

#[derive(sqlx::FromRow)]
struct CallRow {
    id: Uuid,
    call: Json<Call>,
    is_titled_for_channel: bool,
}

/// One call a huddle's session joined.
pub(super) struct CallFacts {
    pub(super) call: CallId,
    pub(super) lifecycle: Call,
    pub(super) is_titled_for_channel: bool,
}

impl CallFacts {
    /// `None` until the call ends.
    pub(super) const fn end_reason(&self) -> Option<CallEndReason> {
        match self.lifecycle {
            Call::Ended { reason, .. } => Some(reason),
            Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => None,
        }
    }

    pub(super) fn state(&self) -> CallState {
        self.lifecycle.kind()
    }
}

impl fmt::Display for CallFacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "call {} {} reason {} titled for the channel: {}",
            self.call,
            self.state().as_str(),
            self.end_reason().map_or("-", CallEndReason::as_str),
            self.is_titled_for_channel
        )
    }
}

pub(super) async fn calls_of(live: &Live, huddle_id: &str) -> anyhow::Result<Vec<CallFacts>> {
    let rows: Vec<CallRow> = live
        .rows_as(
            "SELECT c.id, c.call, (c.title IS NOT DISTINCT FROM $2) AS is_titled_for_channel \
             FROM call_sessions s JOIN calls c ON c.id = s.call_id \
             WHERE s.source_kind = 'slack-huddle' AND s.stream_key = $1 ORDER BY c.started_at",
            &[huddle_id, CHANNEL],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| CallFacts {
            call: CallId::from_uuid(row.id),
            lifecycle: row.call.0,
            is_titled_for_channel: row.is_titled_for_channel,
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct MeetingRow {
    meeting: Uuid,
    revision: i64,
    call: Uuid,
}

/// The meeting of a huddle's call, on its current input revision.
pub(super) struct MeetingFacts {
    pub(super) meeting: MeetingId,
    pub(super) revision: InputRevision,
    /// `None` until the transcript of the revision is stored.
    pub(super) verdict: Option<TranscriptVerdict>,
    pub(super) note: NoteProgress,
}

impl fmt::Display for MeetingFacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = match self.verdict {
            Some(TranscriptVerdict::Kept) => "kept",
            Some(TranscriptVerdict::TooShort) => "too_short",
            None => "-",
        };
        let note = match self.note {
            NoteProgress::CallOpen => "call_open",
            NoteProgress::Note(state) => state.as_str(),
        };
        write!(
            formatter,
            "meeting {} revision {} verdict {verdict} note state {note}",
            self.meeting,
            self.revision.as_i64()
        )
    }
}

/// `None` until the huddle's call ended and opened a meeting. The verdict and the note state
/// come from the store's own readers, which keep their stored names private.
pub(super) async fn meeting_of(
    live: &Live,
    huddle_id: &str,
) -> anyhow::Result<Option<MeetingFacts>> {
    let rows: Vec<MeetingRow> = live
        .rows_as(
            "SELECT m.id AS meeting, m.input_revision AS revision, s.call_id AS call \
             FROM call_sessions s \
             JOIN meetings m ON m.source_id = s.source_kind AND m.stream_key = s.call_id::text \
             WHERE s.source_kind = 'slack-huddle' AND s.stream_key = $1",
            &[huddle_id],
        )
        .await?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    let meeting = MeetingId::from_uuid(row.meeting);
    let revision = InputRevision::from_i64(row.revision);
    let call = CallId::from_uuid(row.call);
    let verdict = live
        .store()
        .transcript(meeting, revision)
        .await?
        .map(|transcript| transcript.verdict);
    let note = live
        .store()
        .recent_calls(RECENT_CALL_LIMIT)
        .await?
        .into_iter()
        .find(|recent| recent.record.id == call)
        .map(|recent| recent.note)
        .with_context(|| format!("call {call} is not among the newest {RECENT_CALL_LIMIT}"))?;
    Ok(Some(MeetingFacts {
        meeting,
        revision,
        verdict,
        note,
    }))
}

#[derive(sqlx::FromRow)]
struct JobRow {
    kind: String,
    state: String,
}

/// One job on the meeting's current input revision.
pub(super) struct JobFacts {
    pub(super) kind: JobKind,
    pub(super) state: JobState,
}

impl fmt::Display for JobFacts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.kind.as_str(), self.state.as_str())
    }
}

/// The jobs on the meeting's current input revision, oldest first.
pub(super) async fn revision_jobs(
    live: &Live,
    meeting: MeetingId,
) -> anyhow::Result<Vec<JobFacts>> {
    let rows: Vec<JobRow> = live
        .rows_as(
            "SELECT j.kind, j.state FROM jobs j JOIN meetings m ON m.id = j.meeting_id \
             WHERE m.id = $1::uuid AND j.input_revision = m.input_revision ORDER BY j.id",
            &[&meeting.to_string()],
        )
        .await?;
    rows.into_iter()
        .map(|row| {
            Ok(JobFacts {
                kind: row.kind.parse()?,
                state: row.state.parse()?,
            })
        })
        .collect()
}

/// Whether every step of the chain has a job and none of the revision's jobs can still move.
pub(super) fn is_chain_settled(jobs: &[JobFacts]) -> bool {
    CHAIN_KINDS
        .iter()
        .all(|kind| jobs.iter().any(|job| job.kind == *kind))
        && is_settled(jobs)
}

/// Whether no job of the revision can still move.
pub(super) fn is_settled(jobs: &[JobFacts]) -> bool {
    !jobs.iter().any(|job| can_move(job.state))
}

const fn can_move(state: JobState) -> bool {
    match state {
        JobState::Queued | JobState::Leased | JobState::WaitingRetry => true,
        JobState::Succeeded | JobState::Failed | JobState::Cancelled => false,
    }
}

/// The note file the projector wrote for the meeting, if any.
pub(super) async fn note_path(live: &Live, meeting: MeetingId) -> anyhow::Result<Option<PathBuf>> {
    let rows: Vec<(String,)> = live
        .rows_as(
            "SELECT note_path FROM note_projections WHERE meeting_id = $1::uuid",
            &[&meeting.to_string()],
        )
        .await?;
    Ok(rows.into_iter().next().map(|(path,)| PathBuf::from(path)))
}
