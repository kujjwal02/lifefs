//! Reading a call's stored lines: the kinds, the time that places a line, and the read that
//! parses only the lines the ownership rule can give the call.

use jiff::Timestamp;
use lifefs_core::{
    CallAudioLine, CallId, ClosedSet, HeardAs, MeetingId, SourceKind, UnknownVariant,
};
use sqlx::PgConnection;
use uuid::Uuid;

use super::ownership::key_book;
use crate::{Error, Result, Store, clock};

/// Where in its capture a line's said time falls, which breaks a tie between two captures that
/// both hold the time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureMoment {
    /// Inside the capture, from its start: a capture start or a transcript window. Of two
    /// captures the newest start wins.
    Inside,
    /// At the capture's end: every other line, which the desktop says at the end of the
    /// capture's last sample. The capture whose end is nearest wins.
    End,
}

/// The kinds of call audio line, as the `type` tag of a stored body names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    CaptureStarted,
    CaptureEnded,
    TranscriptWindow,
    TranscriptsComplete,
    LanguageCheckComplete,
    MediaFinalized,
    Diarization,
    MediaArchived,
    MediaPurged,
    MediaFinalizeFailed,
    MediaPurgeKept,
    MediaRestored,
    MediaErased,
    MediaFragments,
}

impl LineKind {
    pub(crate) const ALL: [Self; 14] = [
        Self::CaptureStarted,
        Self::CaptureEnded,
        Self::TranscriptWindow,
        Self::TranscriptsComplete,
        Self::LanguageCheckComplete,
        Self::MediaFinalized,
        Self::Diarization,
        Self::MediaArchived,
        Self::MediaPurged,
        Self::MediaFinalizeFailed,
        Self::MediaPurgeKept,
        Self::MediaRestored,
        Self::MediaErased,
        Self::MediaFragments,
    ];

    pub(crate) const fn of(line: &CallAudioLine) -> Self {
        match line {
            CallAudioLine::CaptureStarted { .. } => Self::CaptureStarted,
            CallAudioLine::CaptureEnded { .. } => Self::CaptureEnded,
            CallAudioLine::TranscriptWindow { .. } => Self::TranscriptWindow,
            CallAudioLine::TranscriptsComplete { .. } => Self::TranscriptsComplete,
            CallAudioLine::LanguageCheckComplete { .. } => Self::LanguageCheckComplete,
            CallAudioLine::MediaFinalized { .. } => Self::MediaFinalized,
            CallAudioLine::Diarization { .. } => Self::Diarization,
            CallAudioLine::MediaArchived { .. } => Self::MediaArchived,
            CallAudioLine::MediaPurged { .. } => Self::MediaPurged,
            CallAudioLine::MediaFinalizeFailed { .. } => Self::MediaFinalizeFailed,
            CallAudioLine::MediaPurgeKept { .. } => Self::MediaPurgeKept,
            CallAudioLine::MediaRestored { .. } => Self::MediaRestored,
            CallAudioLine::MediaErased { .. } => Self::MediaErased,
            CallAudioLine::MediaFragments { .. } => Self::MediaFragments,
        }
    }

    /// Where in its capture a line of this kind is said.
    pub(crate) const fn moment(self) -> CaptureMoment {
        match self {
            Self::CaptureStarted | Self::TranscriptWindow => CaptureMoment::Inside,
            Self::CaptureEnded
            | Self::TranscriptsComplete
            | Self::LanguageCheckComplete
            | Self::MediaFinalized
            | Self::Diarization
            | Self::MediaArchived
            | Self::MediaPurged
            | Self::MediaFinalizeFailed
            | Self::MediaPurgeKept
            | Self::MediaRestored
            | Self::MediaErased
            | Self::MediaFragments => CaptureMoment::End,
        }
    }

    fn from_tag(tag: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.tag() == tag)
            .ok_or(Error::Corrupt {
                field: "call-audio observation body type",
            })
    }

    /// The `type` tag `CallAudioLine` serializes.
    const fn tag(self) -> &'static str {
        match self {
            Self::CaptureStarted => "capture_started",
            Self::CaptureEnded => "capture_ended",
            Self::TranscriptWindow => "transcript_window",
            Self::TranscriptsComplete => "transcripts_complete",
            Self::LanguageCheckComplete => "language_check_complete",
            Self::MediaFinalized => "media_finalized",
            Self::Diarization => "diarization",
            Self::MediaArchived => "media_archived",
            Self::MediaPurged => "media_purged",
            Self::MediaFinalizeFailed => "media_finalize_failed",
            Self::MediaPurgeKept => "media_purge_kept",
            Self::MediaRestored => "media_restored",
            Self::MediaErased => "media_erased",
            Self::MediaFragments => "media_fragments",
        }
    }
}

/// One stored line the rule gives a call.
pub(crate) struct OwnedLine {
    pub(crate) observation: Uuid,
    pub(crate) received_at: Timestamp,
    pub(crate) line: CallAudioLine,
    /// When the closed capture that holds the line started. `None` when no closed capture of
    /// the key holds it.
    pub(crate) capture_started_at: Option<Timestamp>,
}

/// The lines of `kinds` the ownership rule gives `call`, in no promised order. Only the lines
/// whose time falls in [`super::KeyBook::line_times_of`] are read and parsed.
pub(crate) async fn lines_of_call(
    connection: &mut PgConnection,
    call: CallId,
    kinds: &[LineKind],
) -> Result<Vec<OwnedLine>> {
    let key = sqlx::query_scalar!(
        "SELECT meeting_key FROM calls WHERE id = $1",
        call.as_uuid()
    )
    .fetch_optional(&mut *connection)
    .await?;
    let key = key.ok_or(Error::CallNotFound(call))?;
    let book = key_book(connection, &key).await?;
    let Some(times) = book.line_times_of(call) else {
        return Ok(Vec::new());
    };
    let tags: Vec<&str> = kinds.iter().map(|kind| kind.tag()).collect();
    let from = clock::to_db(times.started_at, "started_at")?;
    let until = times
        .ended_at
        .map(|ended_at| clock::to_db(ended_at, "ended_at"))
        .transpose()?;
    // A stored body's `said_at` is a transcript window's `window_started_at`, every other line's
    // `at`. Postgres may test the conditions in any order, so the cast sits in a CASE that only
    // reaches call audio rows of the kinds in `$3`, whose bodies are checked lines. `$1` is the
    // call audio source.
    let rows = sqlx::query!(
        r#"SELECT id AS "id!", received_at AS "received_at!", raw AS "raw!" FROM (
             SELECT id, received_at, raw,
                    CASE WHEN source_id = $1 AND body ->> 'type' = ANY($3)
                      THEN COALESCE(body ->> 'window_started_at', body ->> 'at')::timestamptz
                    END AS said_at
             FROM observations
             WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = ANY($3)
           ) lines
           WHERE said_at >= $4 AND ($5::timestamptz IS NULL OR said_at <= $5)"#,
        SourceKind::CallAudio.as_str(),
        key,
        // The macro expects `&[String]` for a text array; `&[&str]` encodes the same array.
        &tags as &[&str],
        from,
        until,
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut lines = Vec::new();
    for row in rows {
        let line = read_body(&row.raw)?;
        let line_said_at = said_at(&line);
        if book.owning_call(line_said_at) == Some(call) {
            lines.push(OwnedLine {
                observation: row.id,
                received_at: clock::from_db(row.received_at, "received_at")?,
                capture_started_at: book
                    .capture_started_near(line_said_at, LineKind::of(&line).moment()),
                line,
            });
        }
    }
    Ok(lines)
}

/// One stored line of a key, as the ownership rule places it.
pub(crate) struct KeyLine {
    pub(crate) said_at: Timestamp,
    pub(crate) kind: LineKind,
}

/// The said time and kind of every stored line of `kinds` under `key`, in no promised order.
/// The bodies are not parsed: the ownership rule needs the time only.
pub(crate) async fn line_times_of_key(
    connection: &mut PgConnection,
    key: &str,
    kinds: &[LineKind],
) -> Result<Vec<KeyLine>> {
    let tags: Vec<&str> = kinds.iter().map(|kind| kind.tag()).collect();
    // A stored body's `said_at` is a transcript window's `window_started_at`, every other line's
    // `at`. Postgres may test the conditions in any order, so the cast sits in a CASE that only
    // reaches call audio rows of the kinds in `$3`, whose bodies are checked lines. `$1` is the
    // call audio source.
    let rows = sqlx::query!(
        r#"SELECT body ->> 'type' AS "kind!",
                  CASE WHEN source_id = $1 AND body ->> 'type' = ANY($3)
                    THEN COALESCE(body ->> 'window_started_at', body ->> 'at')::timestamptz
                  END AS "said_at!"
           FROM observations
           WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = ANY($3)"#,
        SourceKind::CallAudio.as_str(),
        key,
        // The macro expects `&[String]` for a text array; `&[&str]` encodes the same array.
        &tags as &[&str],
    )
    .fetch_all(&mut *connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(KeyLine {
                said_at: clock::from_db(row.said_at, "said_at")?,
                kind: LineKind::from_tag(&row.kind)?,
            })
        })
        .collect()
}

/// When each `not_english` transcript window of `key` started, in no promised order. The bodies
/// are not parsed: a window body holds its words, and a rerun asks only where such windows are.
pub(crate) async fn not_english_window_starts(
    connection: &mut PgConnection,
    key: &str,
) -> Result<Vec<Timestamp>> {
    // As in `lines_of_call`, the cast sits in a CASE that only reaches the rows the filter keeps.
    let rows = sqlx::query_scalar!(
        r#"SELECT CASE WHEN source_id = $1 AND body ->> 'type' = $3 AND body ->> 'heard_as' = $4
                    THEN (body ->> 'window_started_at')::timestamptz
                  END AS "window_started_at!"
           FROM observations
           WHERE source_id = $1 AND stream_key = $2 AND body ->> 'type' = $3
             AND body ->> 'heard_as' = $4"#,
        SourceKind::CallAudio.as_str(),
        key,
        LineKind::TranscriptWindow.tag(),
        <&'static str>::from(HeardAs::NotEnglish),
    )
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter()
        .map(|started_at| clock::from_db(started_at, "window_started_at"))
        .collect()
}

/// The call's transcript windows, every stem, ordered by window start and then line id. The
/// windows count whether or not the call has its `transcripts_complete` line yet. Empty when the
/// desktop sent none.
///
/// # Errors
/// [`Error::CallNotFound`], [`Error::Corrupt`] for a stored body that is no call audio line, or
/// [`Error::Database`].
pub async fn transcript_lines(store: &Store, call: CallId) -> Result<Vec<CallAudioLine>> {
    let mut connection = store.pool.acquire().await?;
    let mut windows: Vec<CallAudioLine> =
        lines_of_call(&mut connection, call, &[LineKind::TranscriptWindow])
            .await?
            .into_iter()
            .map(|owned| owned.line)
            .collect();
    windows.sort_by_key(|line| (said_at(line), line.external_id()));
    Ok(windows)
}

/// The time that places a line in a call: the line's own time, for every kind. A
/// `transcripts_complete` line's `at` is the end of its capture's last sample, not the time
/// speech-to-text finished, so it falls in the call it closes.
pub(crate) const fn said_at(line: &CallAudioLine) -> Timestamp {
    match line {
        CallAudioLine::CaptureStarted { at, .. }
        | CallAudioLine::CaptureEnded { at, .. }
        | CallAudioLine::TranscriptsComplete { at, .. }
        | CallAudioLine::LanguageCheckComplete { at, .. }
        | CallAudioLine::Diarization { at, .. } => *at,
        CallAudioLine::MediaFinalized { at, .. }
        | CallAudioLine::MediaFinalizeFailed { at, .. }
        | CallAudioLine::MediaArchived { at, .. }
        | CallAudioLine::MediaPurged { at, .. }
        | CallAudioLine::MediaPurgeKept { at, .. }
        | CallAudioLine::MediaRestored { at, .. }
        | CallAudioLine::MediaErased { at, .. }
        | CallAudioLine::MediaFragments { at, .. } => at.timestamp(),
        CallAudioLine::TranscriptWindow {
            window_started_at, ..
        } => *window_started_at,
    }
}

/// The stored body as a line. A body whose `type` this build does not know names that type and
/// the known ones, so a server rolled back past a new kind says why it cannot read the meeting.
pub(crate) fn read_body(raw: &[u8]) -> Result<CallAudioLine> {
    serde_json::from_slice(raw).map_err(|_| {
        let found = serde_json::from_slice::<serde_json::Value>(raw)
            .ok()
            .and_then(|body| body.get("type")?.as_str().map(str::to_owned));
        match found {
            Some(found) if !CallAudioLine::TYPES.contains(&found.as_str()) => {
                Error::UnknownLineType(UnknownVariant {
                    field: "payload.type",
                    found,
                    expected: CallAudioLine::TYPES.to_vec(),
                })
            }
            Some(_) | None => Error::Corrupt {
                field: "call-audio observation body",
            },
        }
    })
}

/// Whether a meeting's call recorded call audio, which the forced speech-to-text of decision
/// 121 needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAudioPresence {
    /// The server stores no meeting with this id.
    NoMeeting,
    /// The meeting has no call: a chat, or a meeting from another source.
    NoCall,
    /// The call has no capture on this server: the Mac recorded no audio of it.
    NoCapture,
    Captured,
}

/// Whether `meeting`'s call has a `capture_started` line.
///
/// # Errors
/// [`Error::Corrupt`] for a stored body that is no call audio line, or [`Error::Database`].
pub async fn call_audio_presence(store: &Store, meeting: MeetingId) -> Result<CallAudioPresence> {
    let mut connection = store.pool.acquire().await?;
    let row = sqlx::query_scalar!(
        r#"SELECT c.id AS "call?" FROM meetings m
           LEFT JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
           WHERE m.id = $1"#,
        meeting.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?;
    let call = match row {
        None => return Ok(CallAudioPresence::NoMeeting),
        Some(None) => return Ok(CallAudioPresence::NoCall),
        Some(Some(call)) => CallId::from_uuid(call),
    };
    let captures = lines_of_call(&mut connection, call, &[LineKind::CaptureStarted]).await?;
    Ok(if captures.is_empty() {
        CallAudioPresence::NoCapture
    } else {
        CallAudioPresence::Captured
    })
}
