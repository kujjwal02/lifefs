//! Call audio lines: the `call-audio` observations the desktop sends about a call's recording,
//! and which call each one belongs to.
//!
//! The link is a rule, not a row. A line carries its call key (the Meet code or the huddle id),
//! which is `calls.meeting_key`, and a time. `call_audio::ownership` holds the one rule that picks the call
//! from the key's calls and captures, and every reader and writer here asks it. Nothing is
//! written when a line joins, so the link is rebuilt from the observations and the call rows on
//! every read.
//!
//! The lifecycle of a line:
//!
//! - It arrives before its call exists (the audio outbox ran ahead of the Meet or huddle lines).
//!   The observation is stored and belongs to no call. Audio never opens a call. When the Meet or
//!   huddle source opens the call, the rule finds the line on the next read. A
//!   `transcripts_complete` line in this case queues nothing: the call's first transcribe job,
//!   queued when the call ends, reads the lines.
//! - It arrives while the call is open. It is stored and belongs to the call. The call has no
//!   meeting until it ends, so nothing is queued; the first transcribe job reads the lines.
//! - It arrives after the call ended (the usual case: speech-to-text runs after the stop). It is
//!   stored and belongs to the ended call. A `transcripts_complete` line opens a new input
//!   revision over the meeting's same observations, which queues `transcribe` again. An equal
//!   merged transcript then changes nothing downstream: the extraction is reused and the note is
//!   not written.
//! - It arrives twice. The same bytes are `Unchanged` and other bytes under the same id are a
//!   `Conflict`; neither queues anything, so a desktop job that resumes after a kill reruns no
//!   transcript.
//!
//! A new `diarization` line queues nothing in its own write. The intake writes the call's
//! speaker rows after the line is stored and then calls [`rerun_transcript_of_call`], so the
//! merged transcript reads the speaker names. An assign or a merge calls it too.
//!
//! A meeting's input revision lists Meet or huddle observations only. Audio lines are read by
//! call at transcribe time, so the parsers of the call sources never see them. The transcribe
//! step records the audio observations it merged in `meeting_transcript_audio`, per revision.
//! A transcript window belongs to the closed capture that holds its time, and counts only once a
//! `transcripts_complete` line of that capture is stored: a desktop job that hangs midway leaves
//! the captions as they are, and a later rerun merges no partial windows, even when an earlier
//! capture of the same call is complete. Windows and complete lines that no closed capture holds
//! form one group of their own.
//!
//! A capture edge line takes the lock too. Its second edge closes the capture, and the rule
//! then reads the capture, so a line near a call's edge can change call or capture. A call that
//! opens, ends, reopens or settles its end changes the rule too, in the call book's write.
//! Both writes ask the rule for every stored capture start, window, complete and diarization
//! line of the key before and after, in their own transaction (`moves`). A call that gained a
//! diarization line strips its voice vectors again (decision 89), and each call on either side
//! of a move queues its transcribe step again. A call whose diarization moved writes its speaker
//! rows again in that step.

mod lines;
mod moves;
mod ownership;
mod rerun;

use std::collections::BTreeSet;

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallId, CallKey, ClosedSet, InputRevision, MeetingId, ObservationId, SourceKind,
};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::call_media::{MediaLineChange, apply_line_in};
use crate::observations::put_in;
use crate::voice_redaction::strip_redacted_in;
use crate::{NewObservation, ObservationWrite, Result, Store, calls};
pub(crate) use lines::OwnedLine;
pub use lines::transcript_lines;
use lines::{LineKind, lines_of_call};
pub(crate) use lines::{read_body, said_at};
pub(crate) use moves::{CallSpanChange, OwnJob, after_call_span_change};
pub(crate) use ownership::{Span, key_book};
pub use rerun::{TranscriptRerun, rerun_transcript_of_call, rerun_transcript_of_meeting};
use rerun::{book_before_edge, rerun_after_put};

/// One call audio line a transcript reads, with its observation and its capture.
#[derive(Debug, Clone, PartialEq)]
pub struct CallAudioInput {
    pub observation: ObservationId,
    pub line: CallAudioLine,
    /// When the closed capture that holds the line started: the one rule that places a window
    /// in its capture. `None` when no closed capture of the key holds it.
    pub capture_started_at: Option<Timestamp>,
}

/// What [`put_line`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioLineWrite {
    pub observation: ObservationWrite,
    pub rerun: TranscriptRerun,
    /// What the line did to its call's media record.
    pub media: MediaLineChange,
}

/// Whether a write must hold the call book lock while it reads the ownership rule.
enum CallBook {
    /// The write reads the rule to change derived state: the transcript queue, the media
    /// record, or a diarization line's erased voices. A capture edge changes the rule's answer
    /// itself. A call that opens or ends at the same moment, or a voice forget, must not change
    /// the answer.
    Locked,
    /// The write stores the line only. Readers ask the rule later.
    Unlocked,
}

const fn call_book_for(line: &CallAudioLine) -> CallBook {
    match line {
        CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::Diarization { .. }
        | CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. } => CallBook::Locked,
        CallAudioLine::TranscriptWindow { .. } => CallBook::Unlocked,
    }
}

/// Stores a `call-audio` observation whose body is `line`. A new `transcripts_complete` line
/// queues the owning meeting's transcribe step again, in the same transaction and under the call
/// book lock, so a call that ends at the same moment either has its meeting here or queues its
/// first job after this line is stored. A new capture edge queues the step of every call it
/// moved a merged line to or from. The media and diarization lines take the lock too; the
/// transcript windows do not. A new diarization line loses the vectors of the speakers whose voice
/// was forgotten in its call.
///
/// # Errors
/// As [`Store::put_observation`], and [`Error::Database`] when the queue write fails.
pub async fn put_line(
    store: &Store,
    new: &NewObservation,
    line: &CallAudioLine,
) -> Result<AudioLineWrite> {
    let mut transaction = store.pool.begin().await?;
    match call_book_for(line) {
        CallBook::Locked => calls::lock(&mut transaction).await?,
        CallBook::Unlocked => {}
    }
    let book_before = book_before_edge(&mut transaction, line).await?;
    let observation = put_in(&mut transaction, new).await?;
    let media = apply_line_in(&mut transaction, observation, line).await?;
    match (observation, line) {
        (ObservationWrite::Inserted(id), CallAudioLine::Diarization { .. }) => {
            strip_redacted_in(&mut transaction, id.as_uuid(), line).await?;
        }
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::TranscriptsComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. },
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {}
    }
    let rerun = rerun_after_put(&mut transaction, observation, line, book_before).await?;
    transaction.commit().await?;
    Ok(AudioLineWrite {
        observation,
        rerun,
        media,
    })
}

/// When the desktop first started capture for the call. `None` when it recorded no audio, or
/// its `capture_started` line has not arrived.
///
/// # Errors
/// [`Error::CallNotFound`], [`Error::Corrupt`] for a stored body that is no call audio line, or
/// [`Error::Database`].
pub async fn capture_started_at(store: &Store, call: CallId) -> Result<Option<Timestamp>> {
    let mut connection = store.pool.acquire().await?;
    capture_started_at_in(&mut connection, call).await
}

/// [`capture_started_at`] on `connection`.
///
/// # Errors
/// As [`capture_started_at`].
pub async fn capture_started_at_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Option<Timestamp>> {
    Ok(lines_of_call(connection, call, &[LineKind::CaptureStarted])
        .await?
        .iter()
        .map(|owned| said_at(&owned.line))
        .min())
}

/// The call a meeting was made from. `None` for a meeting with no call, such as an import.
///
/// # Errors
/// [`Error::Database`].
pub async fn call_of_meeting(store: &Store, meeting: MeetingId) -> Result<Option<CallId>> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM meetings m
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE m.id = $1",
    )
    .bind(meeting.as_uuid())
    .fetch_optional(&store.pool)
    .await?;
    Ok(id.map(CallId::from_uuid))
}

/// The call's `diarization` lines, each with its observation and its capture, the newest
/// received first. Empty when the desktop sent none yet. [`naming_line`] picks the one that
/// numbers the call's speakers.
///
/// # Errors
/// As [`capture_started_at`].
pub async fn diarization_lines(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<CallAudioInput>> {
    Ok(owned_diarization_lines(connection, call)
        .await?
        .into_iter()
        .map(|owned| CallAudioInput {
            observation: ObservationId::from_uuid(owned.observation),
            capture_started_at: owned.capture_started_at,
            line: owned.line,
        })
        .collect())
}

/// The line that numbers a call's speakers, of `lines` newest first: the newest line that still
/// holds a voice vector, else the newest line. A forget, or the strip of decision 89, can leave
/// a newer line with no vector; its numbers then name nobody the owner confirmed, and no forget
/// could find a voice by them. The speaker rows, the labels and the forget's reference all read
/// this one line.
#[must_use]
pub fn naming_line(lines: &[CallAudioInput]) -> Option<&CallAudioInput> {
    naming_position(lines.iter().map(|input| &input.line)).and_then(|index| lines.get(index))
}

/// The position in `lines`, newest first, of the line [`naming_line`] picks.
pub(crate) fn naming_position<'line>(
    lines: impl IntoIterator<Item = &'line CallAudioLine>,
) -> Option<usize> {
    let holds_vector = |line: &CallAudioLine| match line {
        CallAudioLine::Diarization { voices, .. } => !voices.is_empty(),
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::MediaFinalized { .. }
        | CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaFinalizeFailed { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. } => false,
    };
    let mut line_count = 0;
    for (index, line) in lines.into_iter().enumerate() {
        if holds_vector(line) {
            return Some(index);
        }
        line_count = index + 1;
    }
    (line_count > 0).then_some(0)
}

/// [`diarization_lines`] as the crate reads them. The one order of "newest" for the speakers
/// pipeline and the voice redaction.
pub(crate) async fn owned_diarization_lines(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<OwnedLine>> {
    let mut owned = lines_of_call(connection, call, &[LineKind::Diarization]).await?;
    owned.sort_by_key(|line| std::cmp::Reverse((line.received_at, line.observation)));
    Ok(owned)
}

/// The call audio line stored as `observation`, as it is now: after a redaction or a strip at
/// intake it differs from the bytes the desktop sent. `None` for no such call audio row.
///
/// # Errors
/// [`Error::Corrupt`] for a stored body that is no call audio line, or [`Error::Database`].
pub async fn stored_line(
    store: &Store,
    observation: ObservationId,
) -> Result<Option<CallAudioLine>> {
    let raw: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT raw FROM observations WHERE id = $1 AND source_id = $2")
            .bind(observation.as_uuid())
            .bind(SourceKind::CallAudio.as_str())
            .fetch_optional(&store.pool)
            .await?;
    raw.map(|raw| read_body(&raw)).transpose()
}

impl Store {
    /// The audio lines of the call that produced `meeting`, each with its observation, ordered by
    /// the line's time. A capture's transcript windows are left out until its own
    /// `transcripts_complete` line is stored. Empty when the meeting has no call or the desktop
    /// sent no line.
    ///
    /// # Errors
    /// [`Error::Corrupt`] for a stored body that is no call audio line, or [`Error::Database`].
    pub async fn call_audio_input(&self, meeting: MeetingId) -> Result<Vec<CallAudioInput>> {
        let Some(call) = call_of_meeting(self, meeting).await? else {
            return Ok(Vec::new());
        };
        let mut connection = self.pool.acquire().await?;
        let mut lines: Vec<CallAudioInput> = lines_of_call(&mut connection, call, &LineKind::ALL)
            .await?
            .into_iter()
            .map(|owned| CallAudioInput {
                observation: ObservationId::from_uuid(owned.observation),
                capture_started_at: owned.capture_started_at,
                line: owned.line,
            })
            .collect();
        lines.sort_by_key(|input| said_at(&input.line));
        Ok(finished_windows_only(lines))
    }

    /// Records the audio observations the transcript of `revision` merged.
    ///
    /// # Errors
    /// [`Error::Database`], also when the revision has no input.
    pub async fn put_transcript_audio(
        &self,
        meeting: MeetingId,
        revision: InputRevision,
        observations: &[ObservationId],
    ) -> Result<()> {
        let mut ids: Vec<Uuid> = observations.iter().map(|id| id.as_uuid()).collect();
        ids.sort_unstable();
        ids.dedup();
        sqlx::query(
            "INSERT INTO meeting_transcript_audio (meeting_id, input_revision, observation_ids)
             VALUES ($1, $2, $3)
             ON CONFLICT (meeting_id, input_revision)
             DO UPDATE SET observation_ids = EXCLUDED.observation_ids, recorded_at = now()",
        )
        .bind(meeting.as_uuid())
        .bind(revision.as_i64())
        .bind(ids)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// `lines` without the transcript windows of a capture that has no `transcripts_complete` line.
/// A desktop job closes each capture folder with its own line, said at the end of the capture's
/// last sample, so the line falls in its own capture. A rejoin's second capture then waits for
/// its own job.
fn finished_windows_only(lines: Vec<CallAudioInput>) -> Vec<CallAudioInput> {
    let finished: BTreeSet<Option<Timestamp>> = lines
        .iter()
        .filter(|input| LineKind::of(&input.line) == LineKind::TranscriptsComplete)
        .map(|input| input.capture_started_at)
        .collect();
    lines
        .into_iter()
        .filter(|input| {
            LineKind::of(&input.line) != LineKind::TranscriptWindow
                || finished.contains(&input.capture_started_at)
        })
        .collect()
}

/// The call the ownership rule gives a line of `key` said at `at`. `None` when no call can own
/// it yet.
///
/// # Errors
/// As [`capture_started_at`].
pub async fn owning_call_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
) -> Result<Option<CallId>> {
    Ok(key_book(connection, key.as_str()).await?.owning_call(at))
}
