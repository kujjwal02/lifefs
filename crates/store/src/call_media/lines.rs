//! The media lines of the call-audio source and what each does to its call's record.

use lifefs_core::call_media::step;
use lifefs_core::{
    CallAudioLine, CallFolderName, CallId, CallKey, CallMedia, CallMediaEvent, CaptureEnd,
    DriveFileId, GoogleEmail, MediaManifest,
};
use sqlx::PgConnection;

use super::{MediaLineChange, erase, fragments, local_files, record_transition};
use crate::{ObservationWrite, Result, call_audio, clock};

/// Applies a media line to its call's record, in the caller's transaction.
///
/// A new finalize or archive line applies. A resend of one does not: its first send applied,
/// or [`super::Store::replay_media_lines`] applies the stored line once its call or record
/// exists. A `media_purged`, `media_purge_kept`, `media_restored`, `media_erased` or
/// `media_fragments` line applies
/// on every send of the stored body. A body that differs from the stored one under the same id
/// applies nothing: the record must hold only facts that a stored observation holds. The store keeps only the
/// newest keep and restore report, by its `reported_at`.
pub(crate) async fn apply_line_in(
    connection: &mut PgConnection,
    observation: ObservationWrite,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match (observation, line) {
        (
            ObservationWrite::Inserted(_) | ObservationWrite::Unchanged(_),
            CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. },
        )
        | (ObservationWrite::Inserted(_), _) => apply_media_line(connection, line).await,
        (ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_), _) => {
            Ok(MediaLineChange::NotDue)
        }
    }
}

/// What `line` does to its record now. Applying a finalize or archive line twice changes
/// nothing the second time: `step` refuses a second finalize or archive.
pub(crate) async fn apply_media_line(
    connection: &mut PgConnection,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match line {
        CallAudioLine::MediaFinalized { .. } | CallAudioLine::MediaFinalizeFailed { .. } => {
            finalize_line_in(connection, line).await
        }
        CallAudioLine::MediaArchived {
            call_key,
            at,
            drive_folder_id,
            drive_account,
        } => {
            archive_in(
                connection,
                call_key,
                *at,
                drive_folder_id,
                drive_account.as_ref(),
            )
            .await
        }
        CallAudioLine::MediaPurged {
            call_key,
            at,
            reported_at,
        } => local_files::confirm_purge_in(connection, call_key, *at, *reported_at).await,
        CallAudioLine::MediaPurgeKept {
            call_key,
            at,
            reported_at,
            reason,
        } => local_files::keep_in(connection, call_key, *at, *reported_at, *reason).await,
        CallAudioLine::MediaRestored {
            call_key,
            at,
            reported_at,
        } => local_files::restore_in(connection, call_key, *at, *reported_at).await,
        CallAudioLine::MediaErased {
            call_key,
            at,
            reported_at,
        } => erase::erased_in(connection, call_key, *at, *reported_at).await,
        CallAudioLine::MediaFragments {
            call_key,
            at,
            reported_at,
            report,
        } => fragments::report_in(connection, call_key, *at, *reported_at, *report).await,
        CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::Diarization { .. } => Ok(MediaLineChange::NotDue),
    }
}

/// A finalize line's change to its record.
async fn finalize_line_in(
    connection: &mut PgConnection,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match line {
        CallAudioLine::MediaFinalized {
            call_key,
            at,
            manifest,
            call_folder,
        } => {
            let outcome = FinalizeOutcome::Written {
                manifest,
                call_folder: call_folder.as_ref(),
            };
            finalize_in(connection, call_key, *at, outcome).await
        }
        CallAudioLine::MediaFinalizeFailed {
            call_key,
            at,
            call_folder,
        } => {
            finalize_in(
                connection,
                call_key,
                *at,
                FinalizeOutcome::Failed { call_folder },
            )
            .await
        }
        CallAudioLine::MediaArchived { .. }
        | CallAudioLine::MediaPurged { .. }
        | CallAudioLine::MediaPurgeKept { .. }
        | CallAudioLine::MediaRestored { .. }
        | CallAudioLine::MediaErased { .. }
        | CallAudioLine::MediaFragments { .. }
        | CallAudioLine::CaptureStarted { .. }
        | CallAudioLine::CaptureEnded { .. }
        | CallAudioLine::TranscriptWindow { .. }
        | CallAudioLine::TranscriptsComplete { .. }
        | CallAudioLine::LanguageCheckComplete { .. }
        | CallAudioLine::Diarization { .. } => Ok(MediaLineChange::NotDue),
    }
}

/// How a finalize run ended, as its line says.
#[derive(Clone, Copy)]
enum FinalizeOutcome<'line> {
    Written {
        manifest: &'line MediaManifest,
        call_folder: Option<&'line CallFolderName>,
    },
    Failed {
        call_folder: &'line CallFolderName,
    },
}

impl<'line> FinalizeOutcome<'line> {
    /// The record's manifest and call folder columns.
    fn columns(self) -> Result<(Option<serde_json::Value>, Option<&'line CallFolderName>)> {
        Ok(match self {
            Self::Written {
                manifest,
                call_folder,
            } => (Some(serde_json::to_value(manifest)?), call_folder),
            Self::Failed { call_folder } => (None, Some(call_folder)),
        })
    }

    const fn event(self) -> CallMediaEvent {
        match self {
            Self::Written { .. } => CallMediaEvent::FinalizeSucceeded,
            Self::Failed { .. } => CallMediaEvent::FinalizeFailed,
        }
    }
}

/// `Stems -> Finalizing -> Finalized` or `FinalizeFailed` for a call with no record, and
/// `FinalizeFailed -> Finalizing -> Finalized` for a call whose earlier finalize failed. A call
/// with a finalized record keeps it: `step` refuses `FinalizeStarted` from every later state.
async fn finalize_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    outcome: FinalizeOutcome<'_>,
) -> Result<MediaLineChange> {
    let Some(call) = call_audio::owning_call_in(connection, key, at.timestamp()).await? else {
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
    let ended = match step(&finalizing, &outcome.event()) {
        Ok(ended) => ended,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    let (manifest, call_folder) = outcome.columns()?;
    // A failed record has no manifest and no finalize time; the table's CHECK ties both to the
    // state.
    let written = sqlx::query!(
        "INSERT INTO call_media (call_id, call_key, media_at, state, manifest, finalized_at,
                                 call_folder)
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $5::jsonb IS NULL THEN NULL ELSE now() END, $6)
         ON CONFLICT (call_id) DO UPDATE
         SET call_key = EXCLUDED.call_key, media_at = EXCLUDED.media_at, state = EXCLUDED.state,
             manifest = EXCLUDED.manifest, finalized_at = EXCLUDED.finalized_at,
             call_folder = COALESCE(EXCLUDED.call_folder, call_media.call_folder)
         WHERE call_media.state = $7",
        call.as_uuid(),
        key.as_str(),
        clock::to_db(at.timestamp(), "at")?,
        <&'static str>::from(ended),
        manifest,
        call_folder.map(CallFolderName::as_str),
        <&'static str>::from(CallMedia::FinalizeFailed),
    )
    .execute(&mut *connection)
    .await?;
    // `step` let a finalize run only on no record or a `FinalizeFailed` one, and the row lock
    // holds that. The guard makes the SQL say the same, so it can never overwrite a later state.
    if written.rows_affected() == 0 {
        return Ok(MediaLineChange::NotDue);
    }
    record_transition(
        connection,
        call,
        current,
        CallMediaEvent::FinalizeStarted,
        finalizing,
    )
    .await?;
    record_transition(connection, call, finalizing, outcome.event(), ended).await?;
    // A meeting purge that found no record took the media as absent; this record is its media.
    Ok(MediaLineChange::Moved(
        erase::erase_for_purged_meeting_in(connection, call, ended).await?,
    ))
}

/// A record is `Archived` only with the Drive folder its receipt names. An id that is no Drive
/// id is refused here and by the table's CHECK: the archive crate refuses to look it up, so
/// such a record could never be verified, restored or erased. The account the line names
/// replaces the one the store migration assumed; a line from a desktop that sent none keeps it.
async fn archive_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
    drive_folder_id: &str,
    drive_account: Option<&GoogleEmail>,
) -> Result<MediaLineChange> {
    let drive_account = drive_account.map(GoogleEmail::as_str);
    let Ok(drive_folder_id) = DriveFileId::parse(drive_folder_id) else {
        return Ok(MediaLineChange::BadDriveFolderId);
    };
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match step(&current, &CallMediaEvent::ArchiveVerified) {
        Ok(next) => next,
        Err(refusal) => {
            // An archive that ended after the erase was asked still made a Drive copy, and the
            // desktop's erase must find it.
            erase::note_drive_copy_in(connection, call, current, &drive_folder_id, drive_account)
                .await?;
            return Ok(MediaLineChange::Refused(refusal));
        }
    };
    // A copy that lands while a video purge is due withdraws that mark with its keep reason.
    sqlx::query!(
        "UPDATE call_media
         SET state = $2, drive_folder_id = $3, drive_account = COALESCE($4, drive_account),
             archived_at = now(), purge_marked_at = NULL, purge_kept_reason = NULL,
             purge_kept_at = NULL
         WHERE call_id = $1",
        call.as_uuid(),
        <&'static str>::from(next),
        drive_folder_id.as_str(),
        drive_account,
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

/// The record a media line other than a finalize belongs to: the record of the same key and the
/// same capture. Every media line carries the record's `media_at` as its [`CaptureEnd`], so the
/// match is exact; a line with any other time finds no record and never changes another call of
/// the same key.
pub(super) async fn record_of_line(
    connection: &mut PgConnection,
    key: &CallKey,
    at: CaptureEnd,
) -> Result<Option<(CallId, CallMedia)>> {
    let row = sqlx::query!(
        "SELECT call_id, state FROM call_media WHERE call_key = $1 AND media_at = $2
         FOR UPDATE",
        key.as_str(),
        clock::to_db(at.timestamp(), "at")?,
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
