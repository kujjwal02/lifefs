//! The media lines of the call-audio source and what each does to its call's record.

use jiff::Timestamp;
use lifefs_core::call_media::step;
use lifefs_core::{
    CallAudioLine, CallFolderName, CallId, CallKey, CallMedia, CallMediaEvent, MediaManifest,
};
use sqlx::PgConnection;

use super::{MediaLineChange, record_transition};
use crate::{ObservationWrite, Result, call_audio, clock};

/// Applies a media line to its call's record, in the caller's transaction.
///
/// A new finalize or archive line applies. A resend of one does not: its first send applied,
/// or [`super::Store::replay_media_lines`] applies the stored line once its call or record
/// exists. A `media_purged` line applies on every send, with any bytes. The replay never applies
/// it, so the desktop's send after the purge mark is the only way the report lands. Its content
/// is the call key and the time, both in the external id, so a body stored earlier with other
/// bytes says the same; `confirm_purge_in` still refuses it before the mark.
pub(crate) async fn apply_line_in(
    connection: &mut PgConnection,
    observation: ObservationWrite,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match (observation, line) {
        (
            ObservationWrite::Inserted(_)
            | ObservationWrite::Unchanged(_)
            | ObservationWrite::Conflict(_),
            CallAudioLine::MediaPurged { call_key, at },
        ) => confirm_purge_in(connection, call_key, *at).await,
        (ObservationWrite::Inserted(_), _) => apply_media_line(connection, line).await,
        (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {
            Ok(MediaLineChange::NotDue)
        }
    }
}

/// What `line` does to its record now. Applying a line twice changes nothing the second time:
/// `step` refuses a second finalize or archive, and a delete report keeps its first time.
pub(crate) async fn apply_media_line(
    connection: &mut PgConnection,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match line {
        CallAudioLine::MediaFinalized {
            call_key,
            at,
            manifest,
            call_folder,
        } => finalize_in(connection, call_key, *at, manifest, call_folder.as_ref()).await,
        CallAudioLine::MediaArchived {
            call_key,
            at,
            drive_folder_id,
        } => archive_in(connection, call_key, *at, drive_folder_id).await,
        CallAudioLine::MediaPurged { call_key, at } => {
            confirm_purge_in(connection, call_key, *at).await
        }
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::Diarization { .. } => Ok(MediaLineChange::NotDue),
    }
}

/// `Stems -> Finalizing -> Finalized` for a call with no record. A call that has a record keeps
/// it: `step` refuses `FinalizeStarted` from every state the server stores.
async fn finalize_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
    manifest: &MediaManifest,
    call_folder: Option<&CallFolderName>,
) -> Result<MediaLineChange> {
    let Some(call) = call_audio::owning_call_in(connection, key, at).await? else {
        return Ok(MediaLineChange::NoCall);
    };
    let current = sqlx::query_scalar!(
        "SELECT state FROM call_media WHERE call_id = $1 FOR UPDATE",
        call.as_uuid(),
    )
    .fetch_optional(&mut *connection)
    .await?
    .map(|state| state.parse::<CallMedia>())
    .transpose()?
    .unwrap_or(CallMedia::Stems);
    let finalizing = match step(&current, &CallMediaEvent::FinalizeStarted) {
        Ok(finalizing) => finalizing,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    let finalized = match step(&finalizing, &CallMediaEvent::FinalizeSucceeded) {
        Ok(finalized) => finalized,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    sqlx::query!(
        "INSERT INTO call_media (call_id, call_key, media_at, state, manifest, finalized_at,
                                 call_folder)
         VALUES ($1, $2, $3, $4, $5, now(), $6)",
        call.as_uuid(),
        key.as_str(),
        clock::to_db(at, "at")?,
        <&'static str>::from(finalized),
        serde_json::to_value(manifest)?,
        call_folder.map(CallFolderName::as_str),
    )
    .execute(&mut *connection)
    .await?;
    record_transition(
        connection,
        call,
        current,
        CallMediaEvent::FinalizeStarted,
        finalizing,
    )
    .await?;
    record_transition(
        connection,
        call,
        finalizing,
        CallMediaEvent::FinalizeSucceeded,
        finalized,
    )
    .await?;
    Ok(MediaLineChange::Moved(finalized))
}

/// A record is `Archived` only with the Drive folder its receipt names. An id that is no Drive
/// id is refused here and by the table's CHECK: the archive crate refuses to look it up, so
/// such a record could never be verified, restored or erased.
async fn archive_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
    drive_folder_id: &str,
) -> Result<MediaLineChange> {
    let is_drive_id = !drive_folder_id.is_empty()
        && drive_folder_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    if !is_drive_id {
        return Ok(MediaLineChange::BadDriveFolderId);
    }
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match step(&current, &CallMediaEvent::ArchiveVerified) {
        Ok(next) => next,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    sqlx::query!(
        "UPDATE call_media SET state = $2, drive_folder_id = $3, archived_at = now()
         WHERE call_id = $1",
        call.as_uuid(),
        <&'static str>::from(next),
        drive_folder_id,
    )
    .execute(&mut *connection)
    .await?;
    record_transition(
        connection,
        call,
        current,
        CallMediaEvent::ArchiveVerified,
        next,
    )
    .await?;
    Ok(MediaLineChange::Moved(next))
}

/// Records that the desktop deleted the files of a record the purge job marked. Only a
/// `Purged` record takes the line: the mark is where `media.purge_enabled` and the retention are
/// checked, so a line on any other record is refused and the record stays. A line that arrived
/// before the mark stays refused: the desktop sends it again after the mark.
async fn confirm_purge_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    match current {
        CallMedia::Purged => {}
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::FinalizeFailed => return Ok(MediaLineChange::DeleteNotDue(current)),
    }
    let reported = sqlx::query!(
        "UPDATE call_media SET purged_at = now() WHERE call_id = $1 AND purged_at IS NULL",
        call.as_uuid(),
    )
    .execute(connection)
    .await?;
    Ok(if reported.rows_affected() == 0 {
        MediaLineChange::NotDue
    } else {
        MediaLineChange::DeleteReported
    })
}

/// The record a `media_archived` or `media_purged` line belongs to: the record of the same key
/// and the same capture. The writer sets these lines' `at` to the record's `media_at`, so the
/// match is exact; a line with any other time finds no record and never changes another call
/// of the same key.
async fn record_of_line(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
) -> Result<Option<(CallId, CallMedia)>> {
    let row = sqlx::query!(
        "SELECT call_id, state FROM call_media WHERE call_key = $1 AND media_at = $2
         FOR UPDATE",
        key.as_str(),
        clock::to_db(at, "at")?,
    )
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        Ok((
            CallId::from_uuid(row.call_id),
            row.state.parse::<CallMedia>()?,
        ))
    })
    .transpose()
}
