//! Reading one `call_media` row into a [`CallMediaRecord`]: the times each state needs, the
//! manifest, and the last fragment release report the record still shows.

use jiff::Timestamp;
use lifefs_core::{
    CallFolderName, CallId, CallMedia, CaptureEnd, DriveFileId, FragmentsKept, GoogleEmail,
    PurgeKept,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::fragments::StoredRelease;
use super::{CallMediaRecord, FinalizedFiles, KeptFragments, LocalFiles};
use crate::{Error, Result, clock};

/// One `call_media` row as stored.
pub(super) struct RecordRow {
    pub(super) call_id: Uuid,
    pub(super) call_key: String,
    pub(super) media_at: OffsetDateTime,
    pub(super) state: String,
    pub(super) manifest: Option<serde_json::Value>,
    pub(super) drive_folder_id: Option<String>,
    pub(super) drive_account: Option<String>,
    pub(super) call_folder: Option<String>,
    pub(super) finalized_at: Option<OffsetDateTime>,
    pub(super) archived_at: Option<OffsetDateTime>,
    pub(super) purge_marked_at: Option<OffsetDateTime>,
    pub(super) purge_kept_reason: Option<String>,
    pub(super) purge_kept_at: Option<OffsetDateTime>,
    pub(super) purged_at: Option<OffsetDateTime>,
    pub(super) restored_at: Option<OffsetDateTime>,
    pub(super) erase_requested_at: Option<OffsetDateTime>,
    pub(super) erased_at: Option<OffsetDateTime>,
    /// The newest row of `call_media_fragment_reports`, when the call has one.
    pub(super) fragments_release: Option<String>,
    pub(super) fragments_kept_reason: Option<String>,
    pub(super) fragments_reported_at: Option<OffsetDateTime>,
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

pub(super) fn read_record(row: RecordRow) -> Result<CallMediaRecord> {
    let state = row.state.parse::<CallMedia>()?;
    let local_files = read_local_files(state, &row)?;
    let files = read_files(state, &row)?;
    let restored_at = optional_time(row.restored_at, "restored_at")?;
    let kept_fragments = read_kept_fragments(state, &row)?;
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
        restored_at,
        local_files,
        kept_fragments,
    })
}

/// Whether the call's video is on the Mac in `state`, so its fragments may be too.
const fn holds_video(state: CallMedia) -> bool {
    match state {
        CallMedia::Finalized
        | CallMedia::Archived
        | CallMedia::PurgeDue
        | CallMedia::PurgeKept
        | CallMedia::VideoPurgeDue
        | CallMedia::VideoPurgeKept
        | CallMedia::VideoPurgeWithdrawn => true,
        CallMedia::Stems
        | CallMedia::Finalizing
        | CallMedia::FinalizeFailed
        | CallMedia::Purged
        | CallMedia::VideoPurged
        | CallMedia::EraseDue
        | CallMedia::Erased => false,
    }
}

/// The stored fragment report, when it still stands: the video is on the Mac and no restore
/// came after the report.
fn read_kept_fragments(state: CallMedia, row: &RecordRow) -> Result<KeptFragments> {
    let reported_at = optional_time(
        row.fragments_reported_at,
        "call_media_fragment_reports.reported_at",
    )?;
    let restored_at = optional_time(row.restored_at, "restored_at")?;
    let reason = || -> Result<FragmentsKept> {
        Ok(row
            .fragments_kept_reason
            .as_deref()
            .ok_or(corrupt("call_media_fragment_reports.kept_reason"))?
            .parse::<FragmentsKept>()?)
    };
    let Some(reported_at) = reported_at else {
        return Ok(KeptFragments::NoneKept);
    };
    let is_after_restore = restored_at.is_none_or(|restored_at| restored_at < reported_at);
    if !holds_video(state) || !is_after_restore {
        return Ok(KeptFragments::NoneKept);
    }
    let release = row
        .fragments_release
        .as_deref()
        .ok_or(corrupt("call_media_fragment_reports.release"))?;
    Ok(match StoredRelease::parse(release)? {
        StoredRelease::Kept => KeptFragments::Retrying {
            reason: reason()?,
            kept_at: reported_at,
        },
        StoredRelease::GaveUp => KeptFragments::GaveUp {
            reason: reason()?,
            gave_up_at: reported_at,
        },
        StoredRelease::Released => KeptFragments::NoneKept,
    })
}
