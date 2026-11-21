//! The call folders of a purged meeting that no media record names (decision 97): the stems of
//! a call that never finalized, and a second capture of a call. The meeting purge does not wait
//! for a Mac. In the purge's transaction the store records the call's key and capture window,
//! and the purge-due reply lists it on every poll. A desktop erases each call folder of that key
//! whose start falls in the window. A folder a record named is erased by then already.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallId, CallKey, MeetingId};
use sqlx::PgConnection;

use crate::call_audio::capture_starts_in;
use crate::{Error, Result, Store, clock};

/// How long before a capture's `capture_started` line its call folder may be named. The capture
/// supervisor names the folder at the start command and writes the line at the first sample, up
/// to its 30 s spawn limit later; a helper restart adds its backoff. A folder named earlier than
/// this is left on the Mac, never another call's folder erased.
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

/// Records the capture window of the meeting's call. Records nothing for a meeting with no call
/// or a call with no `capture_started` line: no capture ran, so no folder holds stems.
pub(super) async fn record_stray_stems(
    connection: &mut PgConnection,
    meeting: MeetingId,
) -> Result<()> {
    let Some(call) = sqlx::query!(
        "SELECT c.id, c.meeting_key FROM meetings m
         JOIN calls c ON c.source_kind = m.source_id AND c.id::text = m.stream_key
         WHERE m.id = $1",
        meeting.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(());
    };
    let starts = capture_starts_in(connection, CallId::from_uuid(call.id)).await?;
    let (Some(first), Some(last)) = (starts.first(), starts.last()) else {
        return Ok(());
    };
    let capture_from = clock::to_db(*first - FOLDER_BEFORE_START_LINE, "capture_from")?;
    let capture_to = clock::to_db(*last, "capture_to")?;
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
    Ok(())
}
