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
mod fragments;
mod lines;
mod local_files;
mod purge_mark;
mod record_row;
mod replay;
mod transitions;

use jiff::Timestamp;
use lifefs_core::call_media::CallMediaError;
use lifefs_core::{
    CallFolderName, CallId, CallMedia, CallMediaEvent, CaptureEnd, DriveFileId, FragmentsKept,
    FragmentsReport, GoogleEmail, MediaManifest, PurgeKept,
};
use sqlx::PgConnection;

pub use erase::MediaErase;
pub(crate) use lines::apply_line_in;
pub use purge_mark::PurgeSweep;
pub use replay::MediaReplay;
pub use transitions::{CallMediaCause, CallMediaTransition};

use crate::meeting_pipeline::rerender_note_of_call_in;
use record_row::{RecordRow, read_record};

use crate::{Error, Result, Store};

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

/// The last fragment release report that still stands for the call's video on the Mac
/// (decision 128). A report stops standing once the video leaves the Mac or a restore follows
/// it: the purge deletes the fragments with the video, and a restore brings none back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptFragments {
    /// No pass kept the fragments, the last one released them, or the report no longer stands.
    NoneKept,
    /// The last pass kept every fragment for `reason` at `kept_at`, by the Mac's clock. A later
    /// pass tries again.
    Retrying {
        reason: FragmentsKept,
        kept_at: Timestamp,
    },
    /// The last allowed pass kept every fragment for `reason` at `gave_up_at`. The fragments
    /// stay until the media purge.
    GaveUp {
        reason: FragmentsKept,
        gave_up_at: Timestamp,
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
    pub kept_fragments: KeptFragments,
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
    /// A `media_fragments` line recorded the newest fragment release report.
    FragmentsReported(FragmentsReport),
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
            r#"SELECT m.call_id, m.call_key, m.media_at, m.state, m.manifest, m.drive_folder_id,
                    m.drive_account, m.call_folder,
                    m.finalized_at, m.archived_at, m.purge_marked_at, m.purge_kept_reason,
                    m.purge_kept_at, m.purged_at, m.restored_at, m.erase_requested_at, m.erased_at,
                    newest.release AS "fragments_release?",
                    newest.kept_reason AS "fragments_kept_reason?",
                    newest.reported_at AS "fragments_reported_at?"
             FROM call_media m
             LEFT JOIN LATERAL (
               SELECT release, kept_reason, reported_at FROM call_media_fragment_reports report
               WHERE report.call_id = m.call_id ORDER BY report.reported_at DESC LIMIT 1
             ) newest ON true
             WHERE m.call_id = $1"#,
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
            r#"SELECT m.call_id, m.call_key, m.media_at, m.state, m.manifest, m.drive_folder_id,
                    m.drive_account, m.call_folder,
                    m.finalized_at, m.archived_at, m.purge_marked_at, m.purge_kept_reason,
                    m.purge_kept_at, m.purged_at, m.restored_at, m.erase_requested_at, m.erased_at,
                    newest.release AS "fragments_release?",
                    newest.kept_reason AS "fragments_kept_reason?",
                    newest.reported_at AS "fragments_reported_at?"
             FROM call_media m
             LEFT JOIN LATERAL (
               SELECT release, kept_reason, reported_at FROM call_media_fragment_reports report
               WHERE report.call_id = m.call_id ORDER BY report.reported_at DESC LIMIT 1
             ) newest ON true
             WHERE m.state = ANY($1) ORDER BY m.media_at"#,
            &states as &[&str],
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(read_record).collect()
    }
}
