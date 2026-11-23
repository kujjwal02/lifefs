//! What the database holds for a huddle: its calls, its meeting with the current transcript
//! verdict and note state, the jobs of that revision, and its note file. Ids, states and counts
//! only: the call title and the note path are compared here and never printed.

use std::path::PathBuf;

use anyhow::Context as _;

use super::CHANNEL;
use crate::live::Live;

/// The steps that write a note, in chain order.
pub(super) const CHAIN_KINDS: [&str; 4] =
    ["transcribe", "match_calendar", "extract", "render_note"];
const ACTIVE_JOB_STATES: [&str; 3] = ["queued", "leased", "waiting_retry"];

/// One call a huddle's session joined.
pub(super) struct CallFacts {
    pub(super) call: String,
    pub(super) state: String,
    pub(super) end_reason: String,
    pub(super) is_titled_for_channel: bool,
}

impl std::fmt::Display for CallFacts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "call {} {} reason {} titled for the channel: {}",
            self.call, self.state, self.end_reason, self.is_titled_for_channel
        )
    }
}

pub(super) async fn calls_of(live: &Live, huddle_id: &str) -> anyhow::Result<Vec<CallFacts>> {
    let rows = live
        .rows(
            "SELECT c.id::text, c.state::text, coalesce(c.call->>'reason', '-'), \
                    (c.title IS NOT DISTINCT FROM $2)::text \
             FROM call_sessions s JOIN calls c ON c.id = s.call_id \
             WHERE s.source_kind = 'slack-huddle' AND s.stream_key = $1 ORDER BY c.started_at",
            &[huddle_id, CHANNEL],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let mut columns = row.split(' ');
            let mut next = || columns.next().context("the call row is short");
            Ok(CallFacts {
                call: next()?.to_owned(),
                state: next()?.to_owned(),
                end_reason: next()?.to_owned(),
                is_titled_for_channel: next()? == "true",
            })
        })
        .collect()
}

/// The meeting of a huddle's call, on its current input revision.
pub(super) struct MeetingFacts {
    pub(super) meeting: String,
    pub(super) revision: String,
    /// `-` until the transcript of the revision is stored.
    pub(super) verdict: String,
    pub(super) note_state: String,
}

impl std::fmt::Display for MeetingFacts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "meeting {} revision {} verdict {} note state {}",
            self.meeting, self.revision, self.verdict, self.note_state
        )
    }
}

/// `None` until the huddle's call ended and opened a meeting.
pub(super) async fn meeting_of(
    live: &Live,
    huddle_id: &str,
) -> anyhow::Result<Option<MeetingFacts>> {
    let rows = live
        .rows(
            "SELECT m.id::text, m.input_revision::text, coalesce(t.verdict, '-'), \
                    coalesce(n.note_state, '-') \
             FROM call_sessions s \
             JOIN meetings m ON m.source_id = s.source_kind AND m.stream_key = s.call_id::text \
             LEFT JOIN meeting_transcripts t \
               ON t.meeting_id = m.id AND t.input_revision = m.input_revision \
             LEFT JOIN meeting_note_states n ON n.meeting_id = m.id \
             WHERE s.source_kind = 'slack-huddle' AND s.stream_key = $1",
            &[huddle_id],
        )
        .await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let mut columns = row.split(' ');
    let mut next = || columns.next().context("the meeting row is short");
    Ok(Some(MeetingFacts {
        meeting: next()?.to_owned(),
        revision: next()?.to_owned(),
        verdict: next()?.to_owned(),
        note_state: next()?.to_owned(),
    }))
}

/// `<kind> <state>` of each job on the meeting's current input revision, oldest first.
pub(super) async fn revision_jobs(live: &Live, meeting: &str) -> anyhow::Result<Vec<String>> {
    live.rows(
        "SELECT j.kind::text, j.state::text FROM jobs j JOIN meetings m ON m.id = j.meeting_id \
         WHERE m.id = $1::uuid AND j.input_revision = m.input_revision ORDER BY j.id",
        &[meeting],
    )
    .await
}

/// Whether every step of the chain has a job and none of the revision's jobs can still move.
pub(super) fn is_chain_settled(jobs: &[String]) -> bool {
    CHAIN_KINDS
        .iter()
        .all(|kind| jobs.iter().any(|job| job.split(' ').next() == Some(*kind)))
        && is_settled(jobs)
}

/// Whether no job of the revision can still move.
pub(super) fn is_settled(jobs: &[String]) -> bool {
    !jobs.iter().any(|job| {
        job.split(' ')
            .nth(1)
            .is_some_and(|state| ACTIVE_JOB_STATES.contains(&state))
    })
}

/// The note file the projector wrote for the meeting, if any.
pub(super) async fn note_path(live: &Live, meeting: &str) -> anyhow::Result<Option<PathBuf>> {
    let rows = live
        .rows(
            "SELECT note_path FROM note_projections WHERE meeting_id = $1::uuid",
            &[meeting],
        )
        .await?;
    Ok(rows.first().map(PathBuf::from))
}
