//! Call audio lines: the `call-audio` observations the desktop sends about a call's recording,
//! and which call each one belongs to.
//!
//! The link is a rule, not a row. A line carries its call key (the Meet code or the huddle id),
//! which is `calls.meeting_key`, and a time. One key names many calls (a weekly Meet code, a
//! rejoin after the call ended for good), so the line belongs to the newest call of its key that
//! started no later than the line's time ([`owning_call`]). Nothing is written when a line joins,
//! so the link is rebuilt from the observations and the call rows on every read.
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
//! A meeting's input revision lists Meet or huddle observations only. Audio lines are read by
//! call at transcribe time, so the parsers of the call sources never see them.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, CallId, CallKey, ClosedSet, MeetingId, SourceKind, Stem};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::meeting_pipeline::{Resubmit, Submission, submit_input_in};
use crate::observations::put_in;
use crate::{Error, NewObservation, ObservationWrite, Result, Store, calls, clock};

/// How far a line's time may precede its call's start. The desktop starts capture on the event
/// that also becomes the call's first line, so the two times differ by scheduling only.
const CALL_START_SLACK: SignedDuration = SignedDuration::from_secs(30);

/// What storing a line did to its call's transcript step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptRerun {
    /// The line asks for none: it is not a new `transcripts_complete` line.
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
}

/// Stores a `call-audio` observation whose body is `line`. A new `transcripts_complete` line
/// queues the owning meeting's transcribe step again, in the same transaction and under the call
/// book lock, so a call that ends at the same moment either has its meeting here or queues its
/// first job after this line is stored.
///
/// # Errors
/// As [`Store::put_observation`], and [`Error::Database`] when the queue write fails.
pub async fn put_line(
    store: &Store,
    new: &NewObservation,
    line: &CallAudioLine,
) -> Result<AudioLineWrite> {
    let mut transaction = store.pool.begin().await?;
    calls::lock(&mut transaction).await?;
    let observation = put_in(&mut transaction, new).await?;
    let rerun = match (observation, line) {
        (ObservationWrite::Inserted(_), CallAudioLine::TranscriptsComplete { call_key, at }) => {
            rerun_transcript(&mut transaction, call_key, *at).await?
        }
        (
            ObservationWrite::Inserted(_),
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptWindow { .. },
        )
        | (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {
            TranscriptRerun::NotDue
        }
    };
    transaction.commit().await?;
    Ok(AudioLineWrite { observation, rerun })
}

/// The call's transcript windows, every stem, ordered by window start and then stem. Empty when
/// the desktop sent none yet.
///
/// # Errors
/// [`Error::CallNotFound`], [`Error::Corrupt`] for a stored body that is no call audio line, or
/// [`Error::Database`].
pub async fn transcript_lines(store: &Store, call: CallId) -> Result<Vec<CallAudioLine>> {
    let mut connection = store.pool.acquire().await?;
    let mut windows: Vec<(Timestamp, Stem, CallAudioLine)> = lines_of_call(&mut connection, call)
        .await?
        .into_iter()
        .filter_map(|line| match &line {
            CallAudioLine::TranscriptWindow {
                window_started_at,
                stem,
                ..
            } => Some((*window_started_at, *stem, line)),
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptsComplete { .. } => None,
        })
        .collect();
    windows.sort_by_key(|(window_started_at, stem, _)| (*window_started_at, *stem));
    Ok(windows.into_iter().map(|(_, _, line)| line).collect())
}

/// When the desktop first started capture for the call. `None` when it recorded no audio, or
/// its `capture_started` line has not arrived.
///
/// # Errors
/// As [`transcript_lines`].
pub async fn capture_started_at(store: &Store, call: CallId) -> Result<Option<Timestamp>> {
    let mut connection = store.pool.acquire().await?;
    Ok(lines_of_call(&mut connection, call)
        .await?
        .into_iter()
        .filter_map(|line| match line {
            CallAudioLine::CaptureStarted { at, .. } => Some(at),
            CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::TranscriptsComplete { .. } => None,
        })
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

impl Store {
    /// Every audio line of the call that produced `meeting`, all four kinds, ordered by the
    /// line's time. Empty when the meeting has no call or the desktop sent no line.
    ///
    /// # Errors
    /// [`Error::Corrupt`] for a stored body that is no call audio line, or [`Error::Database`].
    pub async fn call_audio_lines(&self, meeting: MeetingId) -> Result<Vec<CallAudioLine>> {
        let Some(call) = call_of_meeting(self, meeting).await? else {
            return Ok(Vec::new());
        };
        let mut connection = self.pool.acquire().await?;
        let mut lines = lines_of_call(&mut connection, call).await?;
        lines.sort_by_key(said_at);
        Ok(lines)
    }
}

/// A call of one key, as the ownership rule needs it.
#[derive(Debug, Clone, Copy)]
struct KeyedCall {
    id: CallId,
    started_at: Timestamp,
}

/// The call a line said at `at` belongs to: the newest call of the key that had started by
/// then. `None` when every call of the key started later, or the key has no call.
fn owning_call(calls_of_key: &[KeyedCall], at: Timestamp) -> Option<CallId> {
    calls_of_key
        .iter()
        .filter(|call| call.started_at.duration_since(at) <= CALL_START_SLACK)
        .max_by_key(|call| call.started_at)
        .map(|call| call.id)
}

/// The time that places a line in a call. A `transcripts_complete` line's time is when
/// speech-to-text finished, which can be after a later call of the key started, so
/// [`rerun_transcript`] places it by its windows instead.
const fn said_at(line: &CallAudioLine) -> Timestamp {
    match line {
        CallAudioLine::CaptureStarted { at, .. }
        | CallAudioLine::CaptureEnded { at, .. }
        | CallAudioLine::TranscriptsComplete { at, .. } => *at,
        CallAudioLine::TranscriptWindow {
            window_started_at, ..
        } => *window_started_at,
    }
}

fn read_body(raw: &[u8]) -> Result<CallAudioLine> {
    serde_json::from_slice(raw).map_err(|_| Error::Corrupt {
        field: "call-audio observation body",
    })
}

async fn calls_sharing_key(connection: &mut PgConnection, key: &str) -> Result<Vec<KeyedCall>> {
    let rows = sqlx::query("SELECT id, started_at FROM calls WHERE meeting_key = $1")
        .bind(key)
        .fetch_all(connection)
        .await?;
    rows.iter()
        .map(|row| {
            let started_at: OffsetDateTime = row.try_get("started_at")?;
            Ok(KeyedCall {
                id: CallId::from_uuid(row.try_get("id")?),
                started_at: clock::from_db(started_at, "started_at")?,
            })
        })
        .collect()
}

/// Every audio line the ownership rule gives `call`, in no promised order.
async fn lines_of_call(connection: &mut PgConnection, call: CallId) -> Result<Vec<CallAudioLine>> {
    let key: Option<String> = sqlx::query_scalar("SELECT meeting_key FROM calls WHERE id = $1")
        .bind(call.as_uuid())
        .fetch_optional(&mut *connection)
        .await?;
    let key = key.ok_or(Error::CallNotFound(call))?;
    let calls_of_key = calls_sharing_key(connection, &key).await?;
    let bodies: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT raw FROM observations WHERE source_id = $1 AND stream_key = $2")
            .bind(SourceKind::CallAudio.as_str())
            .bind(&key)
            .fetch_all(connection)
            .await?;
    let mut lines = Vec::new();
    for raw in &bodies {
        let line = read_body(raw)?;
        if owning_call(&calls_of_key, said_at(&line)) == Some(call) {
            lines.push(line);
        }
    }
    Ok(lines)
}

/// Queues `transcribe` again for the meeting of the call whose capture just finished
/// speech-to-text. The desktop job sends a capture's windows and then this line, so the window
/// received last names the capture; `completed_at` places the line only when no window came.
async fn rerun_transcript(
    connection: &mut PgConnection,
    key: &CallKey,
    completed_at: Timestamp,
) -> Result<TranscriptRerun> {
    let newest_window: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT raw FROM observations
         WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = 'transcript_window'
         ORDER BY received_at DESC, observed_at DESC, id DESC LIMIT 1",
    )
    .bind(SourceKind::CallAudio.as_str())
    .bind(key.as_str())
    .fetch_optional(&mut *connection)
    .await?;
    let captured_at = match newest_window {
        Some(raw) => said_at(&read_body(&raw)?),
        None => completed_at,
    };
    let calls_of_key = calls_sharing_key(connection, key.as_str()).await?;
    let Some(call) = owning_call(&calls_of_key, captured_at) else {
        return Ok(TranscriptRerun::NoCall);
    };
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
    Ok(match submission {
        Submission::Revised(_) | Submission::Unchanged(_) => TranscriptRerun::Queued,
        Submission::Held(_) => TranscriptRerun::Held,
    })
}
