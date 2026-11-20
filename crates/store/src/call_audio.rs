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
//! The server intake withholds a transcript window said while the call's source was paused
//! (decision 61); [`pause_sources`] names the sources whose switch log judges a line.
//!
//! A new `diarization` line queues nothing in its own write. The intake writes the call's
//! speaker rows after the line is stored and then calls [`rerun_transcript_of_call`], so the
//! merged transcript reads the speaker names. An assign or a merge calls it too.
//!
//! A meeting's input revision lists Meet or huddle observations only. Audio lines are read by
//! call at transcribe time, so the parsers of the call sources never see them. The transcript
//! windows count only once the call has its `transcripts_complete` line: a desktop job that
//! hangs midway leaves the captions as they are, and a later rerun merges no partial windows.

mod lines;
mod ownership;

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallId, CallKey, ClosedSet, MeetingId, ObservationId, SourceKind,
};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::call_media::{MediaLineChange, apply_line_in};
use crate::meeting_pipeline::{Resubmit, Submission, submit_input_in};
use crate::observations::put_in;
use crate::voice_redaction::strip_redacted_in;
use crate::{Error, NewObservation, ObservationWrite, Result, Store, calls};
pub(crate) use lines::OwnedLine;
pub use lines::transcript_lines;
use lines::{LineKind, lines_of_call};
pub(crate) use lines::{read_body, said_at};
pub(crate) use ownership::key_book;

/// What storing a line did to its call's transcript step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptRerun {
    /// The line asks for none: it is not a new `transcripts_complete` or `diarization` line.
    NotDue,
    /// No call of the key owns the capture yet. The lines join when the call opens.
    NoCall,
    /// The call has not ended, so it has no meeting. Its first transcribe job reads the lines.
    CallOpen,
    /// `transcribe` is queued on a new revision of the meeting's input.
    Queued,
    /// A person cancelled the meeting's chain. The revision is stored; their retry runs it.
    Held,
}

/// What [`put_line`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioLineWrite {
    pub observation: ObservationWrite,
    pub rerun: TranscriptRerun,
    /// What the line did to its call's media record.
    pub media: MediaLineChange,
}

/// The sources whose pause judges a call audio line (decision 61: call audio follows the pause
/// of its source).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseSources {
    /// The line's call is a Meet call or a huddle.
    OwningCall(SourceKind),
    /// No call owns the line yet, so the key's source is not known. Both call sources judge it,
    /// so a line said in either pause is withheld.
    EveryCallSource,
}

impl PauseSources {
    #[must_use]
    pub fn sources(&self) -> &[SourceKind] {
        match self {
            Self::OwningCall(source) => std::slice::from_ref(source),
            Self::EveryCallSource => &ownership::CALL_SOURCES,
        }
    }
}

/// Whether a write must hold the call book lock while it reads the ownership rule.
enum CallBook {
    /// The write reads the rule to change derived state: the transcript queue, the media
    /// record, or a diarization line's erased voices. A call that opens or ends at the same
    /// moment, or a voice forget, must not change the answer.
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
        | CallAudioLine::Diarization { .. } => CallBook::Locked,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. } => CallBook::Unlocked,
    }
}

/// Stores a `call-audio` observation whose body is `line`. A new `transcripts_complete` line
/// queues the owning meeting's transcribe step again, in the same transaction and under the call
/// book lock, so a call that ends at the same moment either has its meeting here or queues its
/// first job after this line is stored. The media and diarization lines take the lock too;
/// the other lines do not. A new diarization line loses the vectors of the speakers whose voice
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
            | CallAudioLine::MediaPurged { .. },
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {}
    }
    let rerun = match (observation, line) {
        (ObservationWrite::Inserted(_), CallAudioLine::TranscriptsComplete { call_key, .. }) => {
            rerun_transcript(&mut transaction, call_key, said_at(line)).await?
        }
        // A diarization line queues nothing here: the rerun must read the speaker rows, which
        // the intake writes after this commit. The intake then calls
        // [`rerun_transcript_of_call`].
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::Diarization { .. }
            | CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. },
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {
            TranscriptRerun::NotDue
        }
    };
    transaction.commit().await?;
    Ok(AudioLineWrite {
        observation,
        rerun,
        media,
    })
}

/// The sources whose switch log judges a line of `key` said at `at`.
///
/// # Errors
/// As [`key_book`].
pub async fn pause_sources(store: &Store, key: &CallKey, at: Timestamp) -> Result<PauseSources> {
    let mut connection = store.pool.acquire().await?;
    let book = key_book(&mut connection, key.as_str()).await?;
    Ok(book
        .owner(at)
        .map_or(PauseSources::EveryCallSource, |call| {
            PauseSources::OwningCall(call.source)
        }))
}

/// When the desktop first started capture for the call. `None` when it recorded no audio, or
/// its `capture_started` line has not arrived.
///
/// # Errors
/// [`Error::CallNotFound`], [`Error::Corrupt`] for a stored body that is no call audio line, or
/// [`Error::Database`].
pub async fn capture_started_at(store: &Store, call: CallId) -> Result<Option<Timestamp>> {
    let mut connection = store.pool.acquire().await?;
    Ok(
        lines_of_call(&mut connection, call, &[LineKind::CaptureStarted])
            .await?
            .iter()
            .map(|owned| said_at(&owned.line))
            .min(),
    )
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

/// The call's `diarization` lines, the newest received first. Empty when the desktop sent none
/// yet.
///
/// # Errors
/// As [`capture_started_at`].
pub async fn diarization_lines(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<Vec<CallAudioLine>> {
    Ok(owned_diarization_lines(connection, call)
        .await?
        .into_iter()
        .map(|owned| owned.line)
        .collect())
}

/// [`diarization_lines`] with each line's observation. The one order of "newest" for the
/// speakers pipeline and the voice redaction.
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
    /// The audio lines of the call that produced `meeting`, ordered by the line's time. The
    /// transcript windows are left out until the call has its `transcripts_complete` line.
    /// Empty when the meeting has no call or the desktop sent no line.
    ///
    /// # Errors
    /// [`Error::Corrupt`] for a stored body that is no call audio line, or [`Error::Database`].
    pub async fn call_audio_lines(&self, meeting: MeetingId) -> Result<Vec<CallAudioLine>> {
        let Some(call) = call_of_meeting(self, meeting).await? else {
            return Ok(Vec::new());
        };
        let mut connection = self.pool.acquire().await?;
        let mut lines: Vec<CallAudioLine> = lines_of_call(&mut connection, call, &LineKind::ALL)
            .await?
            .into_iter()
            .map(|owned| owned.line)
            .collect();
        let is_complete = lines
            .iter()
            .any(|line| LineKind::of(line) == LineKind::TranscriptsComplete);
        if !is_complete {
            lines.retain(|line| LineKind::of(line) != LineKind::TranscriptWindow);
        }
        lines.sort_by_key(said_at);
        Ok(lines)
    }
}

/// Queues `transcribe` again for the meeting of the call that owns a new `transcripts_complete`
/// line said at `capture_ended_at`.
async fn rerun_transcript(
    connection: &mut PgConnection,
    key: &CallKey,
    capture_ended_at: Timestamp,
) -> Result<TranscriptRerun> {
    let Some(call) = owning_call_in(connection, key, capture_ended_at).await? else {
        return Ok(TranscriptRerun::NoCall);
    };
    rerun_transcript_in(connection, call).await
}

/// Queues `transcribe` again for the meeting of `call`, after its speaker rows changed: a
/// diarization line was matched, or the owner assigned or merged a speaker. The merged
/// transcript prints speaker names, so it must be merged again to carry the change.
///
/// # Errors
/// [`Error::Corrupt`] when the new revision queued no job, or [`Error::Database`].
pub async fn rerun_transcript_of_call(store: &Store, call: CallId) -> Result<TranscriptRerun> {
    let mut transaction = store.pool.begin().await?;
    calls::lock(&mut transaction).await?;
    let rerun = rerun_transcript_in(&mut transaction, call).await?;
    transaction.commit().await?;
    Ok(rerun)
}

async fn rerun_transcript_in(
    connection: &mut PgConnection,
    call: CallId,
) -> Result<TranscriptRerun> {
    let input = sqlx::query(
        "SELECT m.id, i.observation_ids FROM calls c
         JOIN meetings m ON m.source_id = c.source_kind AND m.stream_key = c.id::text
         JOIN meeting_inputs i ON i.meeting_id = m.id
         WHERE c.id = $1 ORDER BY i.input_revision DESC LIMIT 1",
    )
    .bind(call.as_uuid())
    .fetch_optional(&mut *connection)
    .await?;
    let Some(input) = input else {
        return Ok(TranscriptRerun::CallOpen);
    };
    let meeting = MeetingId::from_uuid(input.try_get("id")?);
    let observations: Vec<Uuid> = input.try_get("observation_ids")?;
    // The same set on a new revision: the audio lines are not in the set, so only `Always`
    // runs the step again.
    let submission = submit_input_in(connection, meeting, observations, Resubmit::Always).await?;
    match submission {
        Submission::Revised(_) => Ok(TranscriptRerun::Queued),
        Submission::Held(_) => Ok(TranscriptRerun::Held),
        // `Resubmit::Always` opens a revision every time, so no job was queued and the rerun
        // is lost if this arm is reached.
        Submission::Unchanged(_) => Err(Error::Corrupt {
            field: "meeting input revision for a transcript rerun",
        }),
    }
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
