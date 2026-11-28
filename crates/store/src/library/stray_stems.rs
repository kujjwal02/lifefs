//! The call folders of a purged meeting that no media record names (decision 97): the stems of
//! a call that never finalized, and a second capture of a call. The meeting purge does not wait
//! for a Mac. In the purge's transaction the store records the call's key and capture window,
//! and the purge-due reply lists it on every poll. A desktop erases each call folder of that key
//! whose start falls in the window. A folder a record named is erased by then already.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallId, CallKey, ClosedSet as _, MeetingId};
use sqlx::PgConnection;

use crate::call_audio::{CALL_SOURCES, capture_starts_in};
use crate::{Error, Result, Store, clock};

/// How long before a capture's `capture_started` line its call folder may be named. The capture
/// supervisor names the folder at the start command and writes the line at the first sample, up
/// to its 30 s spawn limit later; a helper restart adds its backoff. A folder named earlier than
/// this is left on the Mac. The window never reaches back past the previous call of the key or
/// forward to this margin before the next one, so another call's folder stays.
const FOLDER_BEFORE_START_LINE: SignedDuration = SignedDuration::from_mins(2);

/// The call folders a desktop must erase: those of `call_key` that started from `capture_from`
/// to `capture_to`, both included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrayStemsErase {
    pub call_key: CallKey,
    pub capture_from: Timestamp,
    pub capture_to: Timestamp,
}

impl Store {
    /// Every recorded stray stems erase, oldest first.
    ///
    /// # Errors
    ///
    /// [`Error::Corrupt`] for a stored key that does not parse, the database error.
    pub async fn stray_stems_erases(&self) -> Result<Vec<StrayStemsErase>> {
        let rows = sqlx::query!(
            "SELECT call_key, capture_from, capture_to FROM stray_stems_erases
             ORDER BY listed_at, meeting_id"
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(StrayStemsErase {
                    call_key: CallKey::parse(&row.call_key).map_err(|_| Error::Corrupt {
                        field: "stray_stems_erases.call_key",
                    })?,
                    capture_from: clock::from_db(row.capture_from, "capture_from")?,
                    capture_to: clock::from_db(row.capture_to, "capture_to")?,
                })
            })
            .collect()
    }
}

/// What [`record_stray_stems`] recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StrayWindow {
    Recorded,
    /// No call, or a call with no `capture_started` line: no capture ran, so no folder holds
    /// stems.
    NoCapture,
    /// The neighbouring calls' captures leave no time for this call's folders, which stay.
    Empty,
}

/// Records the capture window of the meeting's call.
pub(super) async fn record_stray_stems(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<StrayWindow> {
    // Joins a call to its meeting by the key `calls::read::meeting_of` states.
    let Some(call) = sqlx::query_as!(
        CallRow,
        "SELECT c.id, c.meeting_key, c.started_at FROM meetings m
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE m.id = $1",
        meeting.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(StrayWindow::NoCapture);
    };
    let starts = capture_starts_in(connection, CallId::from_uuid(call.id)).await?;
    let (Some(first), Some(last)) = (starts.first(), starts.last()) else {
        return Ok(StrayWindow::NoCapture);
    };
    let (previous_last, next_first) = neighbour_starts(connection, &call).await?;
    let mut from = *first - FOLDER_BEFORE_START_LINE;
    let mut to = *last;
    // A folder is named no later than its own line, and its name keeps whole seconds.
    if let Some(previous_last) = previous_last {
        from = from.max(next_whole_second(previous_last)?);
    }
    if let Some(next_first) = next_first {
        to = to.min(next_first - FOLDER_BEFORE_START_LINE - SignedDuration::from_secs(1));
    }
    if from > to {
        return Ok(StrayWindow::Empty);
    }
    let capture_from = clock::to_db(from, "capture_from")?;
    let capture_to = clock::to_db(to, "capture_to")?;
    sqlx::query!(
        "INSERT INTO stray_stems_erases (meeting_id, call_key, capture_from, capture_to)
         VALUES ($1, $2, $3, $4) ON CONFLICT (meeting_id) DO NOTHING",
        meeting.as_uuid(),
        call.meeting_key,
        capture_from,
        capture_to,
    )
    .execute(connection)
    .await?;
    Ok(StrayWindow::Recorded)
}

/// The newest `capture_started` of any earlier call of the key and the oldest of any later
/// call, over every call source, as the call book reads the key. A call with no line between
/// them does not hide one further out.
async fn neighbour_starts(
    connection: &mut PgConnection,
    call: &CallRow,
) -> Result<(Option<Timestamp>, Option<Timestamp>)> {
    let call_sources: Vec<String> = CALL_SOURCES
        .map(|source| source.as_str().to_owned())
        .to_vec();
    let others = sqlx::query!(
        r#"SELECT id, (started_at, id) < ($3, $4) AS "is_earlier!" FROM calls
           WHERE source_kind = ANY($1) AND meeting_key = $2 AND id <> $4"#,
        &call_sources,
        call.meeting_key,
        call.started_at,
        call.id,
    )
    .fetch_all(&mut *connection)
    .await?;
    let (mut previous_last, mut next_first) = (None::<Timestamp>, None::<Timestamp>);
    for other in others {
        let starts = capture_starts_in(connection, CallId::from_uuid(other.id)).await?;
        if other.is_earlier {
            previous_last = previous_last.max(starts.last().copied());
        } else if let Some(first) = starts.first().copied() {
            next_first = Some(next_first.map_or(first, |next| next.min(first)));
        }
    }
    Ok((previous_last, next_first))
}

/// The meeting's call, as `record_stray_stems` reads it.
struct CallRow {
    id: uuid::Uuid,
    meeting_key: String,
    started_at: time::OffsetDateTime,
}

/// The first whole second after `at`.
fn next_whole_second(at: Timestamp) -> Result<Timestamp> {
    Timestamp::from_second(at.as_second() + 1).map_err(|_| Error::TimeRange {
        field: "capture_from",
    })
}
