//! One media record per call: where the call's files on the Mac are in their life, and the
//! manifest that names them. The record is derived from the call-audio media lines and from
//! the purge mark. [`Store::replay_media_lines`] rebuilds it from the finalize and archive
//! lines, up to `Archived`.
//!
//! Every state change goes through [`lifefs_core::call_media::step`] and is written to
//! `call_media_transitions`. The server sees no `Stems` or `Finalizing` state: the desktop
//! reports a finished finalize only, so a `media_finalized` line walks
//! `Stems -> Finalizing -> Finalized` in one write, and a `media_finalize_failed` line walks
//! `Stems -> Finalizing -> FinalizeFailed` (decision 88).
//!
//! The purge has two halves. [`Store::mark_media_purge_due`] moves a record
//! `Archived -> Purged` with the `PurgeDue` event, counting the desktop's retention days
//! (decision 84) from the capture end or the last restore: from then on Drive is the copy of
//! record and the desktop may delete the local files. The desktop then deletes them and sends
//! `media_purged`, or keeps them and sends `media_purge_kept` with the reason (decision 79). A
//! `media_restored` line puts a record back to `Archived` with the files on disk.
//! [`LocalFiles`] names the cases, so no reader compares a state with a null time.

mod drive_connection;
mod lines;
mod local_files;
mod replay;

use jiff::Timestamp;
use lifefs_core::call_media::{CallMediaError, step};
use lifefs_core::{
    CallFolderName, CallId, CallMedia, CallMediaEvent, CaptureEnd, DriveFileId, MediaManifest,
    PurgeKept,
};
use lifefs_settings::MediaRetention;
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

pub use drive_connection::{DriveConnection, DriveConnectionWrite};
pub(crate) use lines::apply_line_in;
pub use replay::MediaReplay;

use crate::{Error, Result, Store, calls, clock};

/// Whether the call's media files are on the Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFiles {
    /// The files are in the call folder.
    OnDisk,
    /// The server marked the record due for purge. The desktop has not reported the delete.
    DeleteDue { marked_at: Timestamp },
    /// The server marked the record due for purge, and the desktop's last purge pass kept the
    /// files for `reason`.
    Kept {
        marked_at: Timestamp,
        reason: PurgeKept,
        kept_at: Timestamp,
    },
    /// The desktop reported that it deleted the files.
    Deleted { deleted_at: Timestamp },
}

/// What the finalize left: the manifest of the written files, or nothing after a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinalizedFiles {
    /// The finalize failed. The stems stay on the Mac; no manifest exists.
    Failed,
    Written {
        manifest: MediaManifest,
        finalized_at: Timestamp,
    },
}

/// The media record of one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallMediaRecord {
    pub call_id: CallId,
    pub call_key: String,
    /// The end of the capture's last sample: the `at` of the call's media lines.
    pub media_at: CaptureEnd,
    pub state: CallMedia,
    pub files: FinalizedFiles,
    /// `None` until Drive holds a verified copy.
    pub drive_folder_id: Option<DriveFileId>,
    /// The call folder's name on the Mac. `None` for a record whose finalize line did not
    /// carry it.
    pub call_folder: Option<CallFolderName>,
    pub archived_at: Option<Timestamp>,
    pub local_files: LocalFiles,
}

/// What a call-audio line did to its call's media record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLineChange {
    /// The line is no media line, a finalize or archive resend, or a report that is in place
    /// already.
    NotDue,
    /// The record is now in this state.
    Moved(CallMedia),
    /// No call owns a `media_finalized` or `media_finalize_failed` line yet. The observation is
    /// stored; no record is made.
    NoCall,
    /// A `media_archived`, `media_purged`, `media_purge_kept` or `media_restored` line names a
    /// call key with no media record.
    NoRecord,
    /// The record's state does not take the line's event. The record is unchanged.
    Refused(CallMediaError),
    /// A `media_archived` line names no Drive folder id, or an id with a character other than a
    /// letter, a digit, `-` or `_`. The record is unchanged.
    BadDriveFolderId,
    /// A `media_purged` or `media_purge_kept` line for a record the purge job has not marked,
    /// here in this state. The record is unchanged; the desktop sends the line again after the
    /// mark.
    DeleteNotDue(CallMedia),
    /// A `media_purged` line recorded that the desktop deleted the files.
    DeleteReported,
    /// A `media_purge_kept` line recorded why the desktop kept the files.
    KeptReported(PurgeKept),
}

/// What one purge sweep marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeSweep {
    pub marked: Vec<CallId>,
}

/// Writes one state change of `call`'s record to `call_media_transitions`.
pub(crate) async fn record_transition(
    connection: &mut PgConnection,
    call: CallId,
    from: CallMedia,
    event: CallMediaEvent,
    to: CallMedia,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO call_media_transitions (call_id, from_state, to_state, event)
         VALUES ($1, $2, $3, $4)",
        call.as_uuid(),
        <&'static str>::from(from),
        <&'static str>::from(to),
        <&'static str>::from(event),
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// One `call_media` row as stored.
struct RecordRow {
    call_id: Uuid,
    call_key: String,
    media_at: OffsetDateTime,
    state: String,
    manifest: Option<serde_json::Value>,
    drive_folder_id: Option<String>,
    call_folder: Option<String>,
    finalized_at: Option<OffsetDateTime>,
    archived_at: Option<OffsetDateTime>,
    purge_marked_at: Option<OffsetDateTime>,
    purge_kept_reason: Option<String>,
    purge_kept_at: Option<OffsetDateTime>,
    purged_at: Option<OffsetDateTime>,
}

fn optional_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}

const fn corrupt(field: &'static str) -> Error {
    Error::Corrupt { field }
}

fn read_local_files(state: CallMedia, row: &RecordRow) -> Result<LocalFiles> {
    let marked_at = optional_time(row.purge_marked_at, "purge_marked_at")?;
    let purged_at = optional_time(row.purged_at, "purged_at")?;
    let kept_at = optional_time(row.purge_kept_at, "purge_kept_at")?;
    let reason = row
        .purge_kept_reason
        .as_deref()
        .map(str::parse::<PurgeKept>)
        .transpose()?;
    Ok(match (state, marked_at, purged_at, reason.zip(kept_at)) {
        (CallMedia::Purged, _, Some(deleted_at), _) => LocalFiles::Deleted { deleted_at },
        (CallMedia::Purged, Some(marked_at), None, None) => LocalFiles::DeleteDue { marked_at },
        (CallMedia::Purged, Some(marked_at), None, Some((reason, kept_at))) => LocalFiles::Kept {
            marked_at,
            reason,
            kept_at,
        },
        (CallMedia::Purged, None, None, _) => return Err(corrupt("call_media.purge_marked_at")),
        (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::FinalizeFailed,
            _,
            _,
            _,
        ) => LocalFiles::OnDisk,
    })
}

fn read_files(state: CallMedia, row: &RecordRow) -> Result<FinalizedFiles> {
    let written = match (row.manifest.clone(), row.finalized_at) {
        (Some(manifest), Some(finalized_at)) => Some((manifest, finalized_at)),
        (None, None) => None,
        // The table's CHECK sets both together.
        (Some(_), None) | (None, Some(_)) => return Err(corrupt("call_media.finalized_at")),
    };
    match (state, written) {
        (CallMedia::FinalizeFailed, None) => Ok(FinalizedFiles::Failed),
        (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::Purged,
            Some((manifest, finalized_at)),
        ) => Ok(FinalizedFiles::Written {
            manifest: serde_json::from_value(manifest)?,
            finalized_at: clock::from_db(finalized_at, "finalized_at")?,
        }),
        (CallMedia::FinalizeFailed, Some(_))
        | (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::Purged,
            None,
        ) => Err(corrupt("call_media.manifest")),
    }
}

fn read_record(row: RecordRow) -> Result<CallMediaRecord> {
    let state = row.state.parse::<CallMedia>()?;
    let local_files = read_local_files(state, &row)?;
    let files = read_files(state, &row)?;
    Ok(CallMediaRecord {
        call_id: CallId::from_uuid(row.call_id),
        call_key: row.call_key,
        media_at: CaptureEnd::of_last_sample(clock::from_db(row.media_at, "media_at")?),
        state,
        files,
        drive_folder_id: row
            .drive_folder_id
            .map(|id| DriveFileId::parse(&id))
            .transpose()
            .map_err(|_| corrupt("call_media.drive_folder_id"))?,
        call_folder: row
            .call_folder
            .map(|name| CallFolderName::parse(&name))
            .transpose()
            .map_err(|_| corrupt("call_media.call_folder"))?,
        archived_at: optional_time(row.archived_at, "archived_at")?,
        local_files,
    })
}

impl Store {
    /// The call's media record. `None` when the desktop reported no finalized media for it.
    ///
    /// # Errors
    /// [`Error::CallNotFound`], [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn call_media(&self, call: CallId) -> Result<Option<CallMediaRecord>> {
        let is_known = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM calls WHERE id = $1) AS "is_known!""#,
            call.as_uuid(),
        )
        .fetch_one(&self.pool)
        .await?;
        if !is_known {
            return Err(Error::CallNotFound(call));
        }
        let row = sqlx::query_as!(
            RecordRow,
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, call_folder,
                    finalized_at, archived_at, purge_marked_at, purge_kept_reason, purge_kept_at,
                    purged_at
             FROM call_media WHERE call_id = $1",
            call.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(read_record).transpose()
    }

    /// Moves every record that is `Archived`, and whose capture ended and whose last restore
    /// happened `retention` ago or longer, to `Purged`, through `step` with `PurgeDue`. A record
    /// in any other state is not read, and `step` would refuse it. A restore starts the
    /// retention again, so restored files are not deleted on the next purge pass.
    ///
    /// # Errors
    /// [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn mark_media_purge_due(&self, retention: MediaRetention) -> Result<PurgeSweep> {
        let mut transaction = self.pool.begin().await?;
        calls::lock(&mut transaction).await?;
        let rows = sqlx::query!(
            "SELECT call_id, state FROM call_media
             WHERE state = $1
               AND GREATEST(media_at, restored_at) <= now() - make_interval(days => $2)
             FOR UPDATE",
            <&'static str>::from(CallMedia::Archived),
            i32::from(retention.days()),
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut marked = Vec::new();
        for row in rows {
            let call = CallId::from_uuid(row.call_id);
            let current = row.state.parse::<CallMedia>()?;
            // Only `Archived` rows are read, which `step` takes; a refusal means the table and the
            // lifecycle disagree, so the sweep fails and marks nothing.
            let next = step(&current, &CallMediaEvent::PurgeDue)?;
            sqlx::query!(
                "UPDATE call_media SET state = $2, purge_marked_at = now() WHERE call_id = $1",
                call.as_uuid(),
                <&'static str>::from(next),
            )
            .execute(&mut *transaction)
            .await?;
            record_transition(
                &mut transaction,
                call,
                current,
                CallMediaEvent::PurgeDue,
                next,
            )
            .await?;
            marked.push(call);
        }
        transaction.commit().await?;
        Ok(PurgeSweep { marked })
    }

    /// The records marked due for purge whose delete the desktop has not reported, oldest
    /// capture first. A record whose files the desktop kept is among them: the next purge pass
    /// tries again.
    ///
    /// # Errors
    /// [`Error::StoredVariant`] or [`Error::Database`].
    pub async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>> {
        let rows = sqlx::query_as!(
            RecordRow,
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, call_folder,
                    finalized_at, archived_at, purge_marked_at, purge_kept_reason, purge_kept_at,
                    purged_at
             FROM call_media WHERE state = $1 AND purged_at IS NULL ORDER BY media_at",
            <&'static str>::from(CallMedia::Purged),
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(read_record).collect()
    }
}
