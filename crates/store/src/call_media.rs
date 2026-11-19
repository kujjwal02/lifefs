//! One media record per call: where the call's files on the Mac are in their life, and the
//! manifest that names them. The record is derived from the `media_finalized`, `media_archived`
//! and `media_purged` call-audio observations and from the purge job, so it can be rebuilt.
//!
//! Every state change goes through [`lifefs_core::call_media::step`]. The server sees no
//! `Stems` or `Finalizing` state: the desktop reports a finished finalize only, so a
//! `media_finalized` line walks `Stems -> Finalizing -> Finalized` in one write.
//!
//! The purge has two halves. The purge job moves a record `Archived -> Purged` with the
//! `PurgeDue` event: from then on Drive is the copy of record and the desktop may delete the
//! local files. The desktop then deletes them and sends `media_purged`, which sets `purged_at`.
//! [`LocalFiles`] names the three cases, so no reader compares a state with a null time.

use jiff::Timestamp;
use lifefs_core::call_media::{CallMediaError, step};
use lifefs_core::{
    CallAudioLine, CallFolderName, CallId, CallKey, CallMedia, CallMediaEvent, MediaManifest,
};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use crate::{Error, ObservationWrite, Result, Store, call_audio, calls, clock};

/// Whether the call's media files are on the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFiles {
    /// The files are in the call folder.
    OnDisk,
    /// The server marked the record due for purge. The desktop has not reported the delete.
    DeleteDue { marked_at: Timestamp },
    /// The desktop reported that it deleted the files.
    Deleted { deleted_at: Timestamp },
}

/// The media record of one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallMediaRecord {
    pub call_id: CallId,
    pub call_key: String,
    /// The end of the capture's last sample: the `at` of the call's media lines.
    pub media_at: Timestamp,
    pub state: CallMedia,
    pub manifest: MediaManifest,
    /// `None` until Drive holds a verified copy.
    pub drive_folder_id: Option<String>,
    pub finalized_at: Timestamp,
    pub archived_at: Option<Timestamp>,
    pub local_files: LocalFiles,
}

/// What a call-audio line did to its call's media record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLineChange {
    /// The line is no media line, or its observation was stored before.
    NotDue,
    /// The record is now in this state.
    Moved(CallMedia),
    /// No call owns a `media_finalized` line yet. The observation is stored; no record is made.
    NoCall,
    /// A `media_archived` or `media_purged` line names a call key with no media record.
    NoRecord,
    /// The record's state does not take the line's event. The record is unchanged.
    Refused(CallMediaError),
}

/// What one purge sweep marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeSweep {
    pub marked: Vec<CallId>,
}

/// Applies a newly stored media line to its call's record, in the caller's transaction.
/// Every other line, and a line stored before, changes nothing.
pub(crate) async fn apply_line_in(
    connection: &mut PgConnection,
    observation: ObservationWrite,
    line: &CallAudioLine,
) -> Result<MediaLineChange> {
    match observation {
        ObservationWrite::Inserted(_) => {}
        ObservationWrite::Unchanged(_) | ObservationWrite::Conflict(_) => {
            return Ok(MediaLineChange::NotDue);
        }
    }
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
    let current = sqlx::query_scalar::<_, String>(
        "SELECT state FROM call_media WHERE call_id = $1 FOR UPDATE",
    )
    .bind(call.as_uuid())
    .fetch_optional(&mut *connection)
    .await?
    .map(|state| state.parse::<CallMedia>())
    .transpose()?
    .unwrap_or(CallMedia::Stems);
    let finalized = step(&current, &CallMediaEvent::FinalizeStarted)
        .and_then(|finalizing| step(&finalizing, &CallMediaEvent::FinalizeSucceeded));
    let next = match finalized {
        Ok(next) => next,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    sqlx::query(
        "INSERT INTO call_media (call_id, call_key, media_at, state, manifest, finalized_at,
                                 call_folder)
         VALUES ($1, $2, $3, $4, $5, now(), $6)",
    )
    .bind(call.as_uuid())
    .bind(key.as_str())
    .bind(clock::to_db(at, "at")?)
    .bind(<&'static str>::from(next))
    .bind(serde_json::to_value(manifest)?)
    .bind(call_folder.map(CallFolderName::as_str))
    .execute(connection)
    .await?;
    Ok(MediaLineChange::Moved(next))
}

async fn archive_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
    drive_folder_id: &str,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match step(&current, &CallMediaEvent::ArchiveVerified) {
        Ok(next) => next,
        Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
    };
    sqlx::query(
        "UPDATE call_media SET state = $2, drive_folder_id = $3, archived_at = now()
         WHERE call_id = $1",
    )
    .bind(call.as_uuid())
    .bind(<&'static str>::from(next))
    .bind(drive_folder_id)
    .execute(connection)
    .await?;
    Ok(MediaLineChange::Moved(next))
}

/// Records that the desktop deleted the files. The usual record is already `Purged`: the purge
/// job marked it, and the line sets `purged_at`. A record still `Archived` means the files went
/// without the job's mark; `step` takes `PurgeDue` from `Archived`, so the record follows the
/// disk. From any other state `step` refuses, the record stays, and the caller logs it.
async fn confirm_purge_in(
    connection: &mut PgConnection,
    key: &CallKey,
    at: Timestamp,
) -> Result<MediaLineChange> {
    let Some((call, current)) = record_of_line(connection, key, at).await? else {
        return Ok(MediaLineChange::NoRecord);
    };
    let next = match current {
        CallMedia::Purged => current,
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::FinalizeFailed => match step(&current, &CallMediaEvent::PurgeDue) {
            Ok(next) => next,
            Err(refusal) => return Ok(MediaLineChange::Refused(refusal)),
        },
    };
    sqlx::query(
        "UPDATE call_media
         SET state = $2, purge_marked_at = coalesce(purge_marked_at, now()),
             purged_at = coalesce(purged_at, now())
         WHERE call_id = $1",
    )
    .bind(call.as_uuid())
    .bind(<&'static str>::from(next))
    .execute(connection)
    .await?;
    Ok(MediaLineChange::Moved(next))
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
    let row = sqlx::query(
        "SELECT call_id, state FROM call_media WHERE call_key = $1 AND media_at = $2
         FOR UPDATE",
    )
    .bind(key.as_str())
    .bind(clock::to_db(at, "at")?)
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        let state: String = row.try_get("state")?;
        Ok((
            CallId::from_uuid(row.try_get("call_id")?),
            state.parse::<CallMedia>()?,
        ))
    })
    .transpose()
}

fn optional_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}

fn read_record(row: &PgRow) -> Result<CallMediaRecord> {
    let state = row.try_get::<String, _>("state")?.parse::<CallMedia>()?;
    let marked_at = optional_time(row.try_get("purge_marked_at")?, "purge_marked_at")?;
    let purged_at = optional_time(row.try_get("purged_at")?, "purged_at")?;
    let local_files = match (state, marked_at, purged_at) {
        (CallMedia::Purged, _, Some(deleted_at)) => LocalFiles::Deleted { deleted_at },
        (CallMedia::Purged, Some(marked_at), None) => LocalFiles::DeleteDue { marked_at },
        (CallMedia::Purged, None, None) => {
            return Err(Error::Corrupt {
                field: "call_media.purge_marked_at",
            });
        }
        (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::FinalizeFailed,
            _,
            _,
        ) => LocalFiles::OnDisk,
    };
    Ok(CallMediaRecord {
        call_id: CallId::from_uuid(row.try_get("call_id")?),
        call_key: row.try_get("call_key")?,
        media_at: clock::from_db(row.try_get("media_at")?, "media_at")?,
        state,
        manifest: serde_json::from_value(row.try_get("manifest")?)?,
        drive_folder_id: row.try_get("drive_folder_id")?,
        finalized_at: clock::from_db(row.try_get("finalized_at")?, "finalized_at")?,
        archived_at: optional_time(row.try_get("archived_at")?, "archived_at")?,
        local_files,
    })
}

impl Store {
    /// The call's media record. `None` when the desktop reported no finalized media for it.
    ///
    /// # Errors
    /// [`Error::CallNotFound`], [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn call_media(&self, call: CallId) -> Result<Option<CallMediaRecord>> {
        let is_known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM calls WHERE id = $1)")
                .bind(call.as_uuid())
                .fetch_one(&self.pool)
                .await?;
        if !is_known {
            return Err(Error::CallNotFound(call));
        }
        let row = sqlx::query(
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, finalized_at,
                    archived_at, purge_marked_at, purged_at
             FROM call_media WHERE call_id = $1",
        )
        .bind(call.as_uuid())
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(read_record).transpose()
    }

    /// Moves every record that is `Archived` and whose call's capture ended at least
    /// `retention_days` ago to `Purged`, through `step` with `PurgeDue`. A record in any other
    /// state is not read, and `step` would refuse it.
    ///
    /// # Errors
    /// [`Error::Invalid`] for zero days, [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn mark_media_purge_due(&self, retention_days: u32) -> Result<PurgeSweep> {
        if retention_days == 0 {
            return Err(Error::Invalid {
                field: "retention_days",
                reason: "must be at least 1",
            });
        }
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query(
            "SELECT call_id, state FROM call_media
             WHERE state = $1 AND media_at <= now() - make_interval(days => $2)
             FOR UPDATE",
        )
        .bind(<&'static str>::from(CallMedia::Archived))
        .bind(i32::try_from(retention_days).map_err(|_| Error::Invalid {
            field: "retention_days",
            reason: "is too large",
        })?)
        .fetch_all(&mut *transaction)
        .await?;
        let mut marked = Vec::new();
        for row in &rows {
            let call = CallId::from_uuid(row.try_get("call_id")?);
            let current = row.try_get::<String, _>("state")?.parse::<CallMedia>()?;
            // A refusal leaves the record as it is: the files stay.
            let Ok(next) = step(&current, &CallMediaEvent::PurgeDue) else {
                continue;
            };
            sqlx::query(
                "UPDATE call_media SET state = $2, purge_marked_at = now() WHERE call_id = $1",
            )
            .bind(call.as_uuid())
            .bind(<&'static str>::from(next))
            .execute(&mut *transaction)
            .await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked })
    }

    /// The records marked due for purge whose delete the desktop has not reported, oldest
    /// capture first.
    ///
    /// # Errors
    /// [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>> {
        let rows = sqlx::query(
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, finalized_at,
                    archived_at, purge_marked_at, purged_at
             FROM call_media WHERE state = $1 AND purged_at IS NULL ORDER BY media_at",
        )
        .bind(<&'static str>::from(CallMedia::Purged))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(read_record).collect()
    }
}
