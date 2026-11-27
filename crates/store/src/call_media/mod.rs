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
//! `Archived -> PurgeDue`, counting the desktop's retention days (decision 84) from the capture
//! end or the last restore: from then on Drive is the copy of record and the desktop may delete
//! the local files. The desktop then deletes them and sends `media_purged` (`-> Purged`), or
//! keeps them and sends `media_purge_kept` with the reason (`-> PurgeKept`, decision 79). A
//! `media_restored` line puts a record back to `Archived` with the files on disk.
//!
//! The meeting purge asks for the erase of a purged meeting's media through
//! [`Store::request_media_erase`] (`-> EraseDue`, decision 93); the purge-due poll lists the
//! record, and the desktop's `media_erased` line moves it to `Erased`. [`LocalFiles`] reads the
//! times that belong to each state, so no reader compares a state with a null time.

mod erase;
mod lines;
mod local_files;
mod purge_mark;
mod replay;
mod transitions;

use jiff::Timestamp;
use lifefs_core::call_media::CallMediaError;
use lifefs_core::{
    CallFolderName, CallId, CallMedia, CallMediaEvent, CaptureEnd, DriveFileId, GoogleEmail,
    MediaManifest, PurgeKept,
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

pub use erase::MediaErase;
pub(crate) use lines::apply_line_in;
pub use purge_mark::PurgeSweep;
pub use replay::MediaReplay;
pub use transitions::{CallMediaCause, CallMediaTransition};

use crate::meeting_pipeline::rerender_note_of_call_in;
use crate::{Error, Result, Store, clock};

/// Whether the call's media files are on the Mac, with the times of the record's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFiles {
    /// The files are in the call folder.
    OnDisk,
    /// `PurgeDue` or `VideoPurgeDue`: the server marked the record. The desktop has not
    /// reported the delete.
    DeleteDue { marked_at: Timestamp },
    /// `PurgeKept` or `VideoPurgeKept`: the desktop's last purge pass kept the files for
    /// `reason`, at `kept_at` by the Mac's clock.
    Kept {
        marked_at: Timestamp,
        reason: PurgeKept,
        kept_at: Timestamp,
    },
    /// `Purged`: the desktop deleted the files at `deleted_at`, by the Mac's clock for a line
    /// that carries its report time.
    Deleted { deleted_at: Timestamp },
    /// `VideoPurged` (decision 112): the desktop deleted the video at `deleted_at`. The stems
    /// stay on the Mac.
    VideoDeleted { deleted_at: Timestamp },
    /// `EraseDue`: the meeting purge asked for every copy to go. The files may still be there.
    EraseDue { requested_at: Timestamp },
    /// `Erased`: the desktop erased the call folder and the Drive folder.
    Erased { erased_at: Timestamp },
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
    /// The Google account whose Drive holds the copy. `None` while there is no copy, or for a
    /// copy whose `media_archived` line named no account and that no account kept at the store
    /// migration `drive_copy`: an erase then never reads a missing folder as erased.
    pub drive_account: Option<GoogleEmail>,
    /// The call folder's name on the Mac. `None` for a record whose finalize line did not
    /// carry it.
    pub call_folder: Option<CallFolderName>,
    pub archived_at: Option<Timestamp>,
    /// When the desktop last put the files back from Drive, by the Mac's clock. The retention
    /// counts from the later of this and `media_at`.
    pub restored_at: Option<Timestamp>,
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
    /// A `media_archived`, `media_purged`, `media_purge_kept`, `media_restored` or
    /// `media_erased` line names a call key with no media record.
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
    /// A `media_purged` line recorded that the desktop deleted the files, or the video alone
    /// for a video purge; the state says which.
    DeleteReported(CallMedia),
    /// A `media_purge_kept` line recorded why the desktop kept the files.
    KeptReported(PurgeKept),
    /// A `media_erased` line recorded that every copy of a purged meeting's media is gone.
    EraseReported,
}

/// Writes one state change of `call`'s record to `call_media_transitions`. A change to where the
/// files are renders the call's note again, since its Recording section shows it (decision 115).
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
    .execute(&mut *connection)
    .await?;
    if moves_note_links(event) {
        rerender_note_of_call_in(connection, call).await?;
    }
    Ok(())
}

/// Whether the event changes what the note's Recording section shows: the files, the place of
/// each, or the Drive folder.
const fn moves_note_links(event: CallMediaEvent) -> bool {
    match event {
        CallMediaEvent::FinalizeSucceeded
        | CallMediaEvent::FinalizeFailed
        | CallMediaEvent::ArchiveVerified
        | CallMediaEvent::Restored
        | CallMediaEvent::LocalFilesDeleted => true,
        // A mark or a keep leaves the files where they are, and an erase follows the meeting's
        // purge, which leaves no note to render.
        CallMediaEvent::FinalizeStarted
        | CallMediaEvent::PurgeDue
        | CallMediaEvent::PurgeKept
        | CallMediaEvent::VideoPurgeDue
        | CallMediaEvent::VideoPurgeWithdrawn
        | CallMediaEvent::EraseRequested
        | CallMediaEvent::Erased => false,
    }
}

/// One `call_media` row as stored.
struct RecordRow {
    call_id: Uuid,
    call_key: String,
    media_at: OffsetDateTime,
    state: String,
    manifest: Option<serde_json::Value>,
    drive_folder_id: Option<String>,
    drive_account: Option<String>,
    call_folder: Option<String>,
    finalized_at: Option<OffsetDateTime>,
    archived_at: Option<OffsetDateTime>,
    purge_marked_at: Option<OffsetDateTime>,
    purge_kept_reason: Option<String>,
    purge_kept_at: Option<OffsetDateTime>,
    purged_at: Option<OffsetDateTime>,
    restored_at: Option<OffsetDateTime>,
    erase_requested_at: Option<OffsetDateTime>,
    erased_at: Option<OffsetDateTime>,
}

fn optional_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Option<Timestamp>> {
    at.map(|at| clock::from_db(at, field)).transpose()
}

const fn corrupt(field: &'static str) -> Error {
    Error::Corrupt { field }
}

/// The time a state needs. The table's CHECK constraints set each one exactly in its states.
fn required_time(at: Option<OffsetDateTime>, field: &'static str) -> Result<Timestamp> {
    clock::from_db(at.ok_or(corrupt(field))?, field)
}

fn read_local_files(state: CallMedia, row: &RecordRow) -> Result<LocalFiles> {
    let marked_at = || required_time(row.purge_marked_at, "call_media.purge_marked_at");
    Ok(match state {
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::Finalized
        | CallMedia::VideoPurgeWithdrawn
        | CallMedia::Archived
        | CallMedia::FinalizeFailed => LocalFiles::OnDisk,
        CallMedia::PurgeDue | CallMedia::VideoPurgeDue => LocalFiles::DeleteDue {
            marked_at: marked_at()?,
        },
        CallMedia::PurgeKept | CallMedia::VideoPurgeKept => LocalFiles::Kept {
            marked_at: marked_at()?,
            reason: row
                .purge_kept_reason
                .as_deref()
                .ok_or(corrupt("call_media.purge_kept_reason"))?
                .parse::<PurgeKept>()?,
            kept_at: required_time(row.purge_kept_at, "call_media.purge_kept_at")?,
        },
        CallMedia::Purged => LocalFiles::Deleted {
            deleted_at: required_time(row.purged_at, "call_media.purged_at")?,
        },
        CallMedia::VideoPurged => LocalFiles::VideoDeleted {
            deleted_at: required_time(row.purged_at, "call_media.purged_at")?,
        },
        CallMedia::EraseDue => LocalFiles::EraseDue {
            requested_at: required_time(row.erase_requested_at, "call_media.erase_requested_at")?,
        },
        CallMedia::Erased => LocalFiles::Erased {
            erased_at: required_time(row.erased_at, "call_media.erased_at")?,
        },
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
        // An erase can follow a failed finalize, which wrote no manifest.
        (CallMedia::FinalizeFailed | CallMedia::EraseDue | CallMedia::Erased, None) => {
            Ok(FinalizedFiles::Failed)
        }
        (
            CallMedia::Stems
            | CallMedia::Finalizing
            | CallMedia::Finalized
            | CallMedia::Archived
            | CallMedia::PurgeDue
            | CallMedia::PurgeKept
            | CallMedia::Purged
            | CallMedia::VideoPurgeDue
            | CallMedia::VideoPurgeKept
            | CallMedia::VideoPurged
            | CallMedia::VideoPurgeWithdrawn
            | CallMedia::EraseDue
            | CallMedia::Erased,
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
            | CallMedia::PurgeDue
            | CallMedia::PurgeKept
            | CallMedia::Purged
            | CallMedia::VideoPurgeDue
            | CallMedia::VideoPurgeKept
            | CallMedia::VideoPurged
            | CallMedia::VideoPurgeWithdrawn,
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
        drive_account: row
            .drive_account
            .map(|email| GoogleEmail::parse(&email))
            .transpose()
            .map_err(|_| corrupt("call_media.drive_account"))?,
        call_folder: row
            .call_folder
            .map(|name| CallFolderName::parse(&name))
            .transpose()
            .map_err(|_| corrupt("call_media.call_folder"))?,
        archived_at: optional_time(row.archived_at, "archived_at")?,
        restored_at: optional_time(row.restored_at, "restored_at")?,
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
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, drive_account,
                    call_folder,
                    finalized_at, archived_at, purge_marked_at, purge_kept_reason, purge_kept_at,
                    purged_at, restored_at, erase_requested_at, erased_at
             FROM call_media WHERE call_id = $1",
            call.as_uuid(),
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(read_record).transpose()
    }

    /// The records in `states`, oldest capture first.
    pub(super) async fn records_in(&self, states: &[CallMedia]) -> Result<Vec<CallMediaRecord>> {
        let states: Vec<&'static str> = states.iter().map(|&state| state.into()).collect();
        let rows = sqlx::query_as!(
            RecordRow,
            "SELECT call_id, call_key, media_at, state, manifest, drive_folder_id, drive_account,
                    call_folder,
                    finalized_at, archived_at, purge_marked_at, purge_kept_reason, purge_kept_at,
                    purged_at, restored_at, erase_requested_at, erased_at
             FROM call_media WHERE state = ANY($1) ORDER BY media_at",
            &states as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(read_record).collect()
    }
}
