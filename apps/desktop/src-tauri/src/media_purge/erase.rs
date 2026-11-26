//! The erase list of `POST /media/purge-due` (decision 87): every copy of a purged meeting's
//! media (decision 93), the voice vectors the server erased from a redacted line (decision 58),
//! and the stems of a call that never finalized (decision 97, in `stray_stems`). A meeting's erase removes the whole
//! call folder and the Drive folder through
//! `lifefs_media_archive::erase_call_media`, then writes a `media_erased` line. A voice erase
//! needs no line: the server lists every redaction on every poll, and the erase repeats as a
//! no-op.
//!
//! A meeting's media is erased only when all of these hold:
//!
//! - The order names the call folder, and the folder's name gives the order's call key.
//! - The folder's desktop job is not queued, running or waiting for a retry.
//! - The folder is on this Mac, or this Mac's job queue still holds its row: a Mac that never
//!   held the folder leaves the order to the Mac that did.
//! - Drive access is granted when the call was archived, so the Drive copy goes too.
//!
//! Anything else leaves both copies, and the server lists the order again at the next poll.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallFolderName, CallKey, CaptureEnd, DriveFileId, GoogleEmail};
use lifefs_desktop_jobs::{JobRow, VoiceErase, erase_diarized_voices};
use serde::Deserialize;

use super::PurgeGate;
use super::folder_match::folders_of_key;
use super::report::enqueue_line;
use lifefs_outbox::Outbox;

/// One entry of the reply's `erase` list: the server's `EraseOrder`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum EraseOrder {
    MeetingMedia {
        call_key: CallKey,
        media_at: CaptureEnd,
        call_folder: Option<CallFolderName>,
        drive_folder_id: Option<DriveFileId>,
        /// Absent when the server does not know the account that holds the copy.
        #[serde(default)]
        drive_account: Option<GoogleEmail>,
    },
    Voice {
        call_key: CallKey,
        external_id: String,
        speakers: Vec<u8>,
    },
    StrayStems {
        call_key: CallKey,
        capture_from: Timestamp,
        capture_to: Timestamp,
    },
    /// A kind a newer server lists. Skipped, so the rest of the reply still runs.
    #[serde(other)]
    Unknown,
}

/// Carries out every voice erase, on the blocking thread: the record reads and writes are
/// file IO.
pub(super) fn erase_voices(calls_dir: &Path, orders: &[EraseOrder]) {
    for order in orders {
        match order {
            EraseOrder::Voice {
                call_key,
                external_id,
                speakers,
            } => erase_voice(calls_dir, call_key, external_id, speakers),
            EraseOrder::MeetingMedia { .. }
            | EraseOrder::StrayStems { .. }
            | EraseOrder::Unknown => {}
        }
    }
}

fn erase_voice(calls_dir: &Path, call_key: &CallKey, external_id: &str, speakers: &[u8]) {
    for folder_name in folders_of_key(calls_dir, call_key) {
        let folder = calls_dir.join(folder_name);
        match erase_diarized_voices(&folder, call_key, external_id, speakers) {
            Ok(VoiceErase::Erased | VoiceErase::OtherLine) => {}
            Err(error) => crate::log::warn(
                error.kind(),
                "a redacted speaker's voice could not be erased from a call folder; the next \
                 check tries again",
            ),
        }
    }
}

/// Carries out every meeting erase, one after another.
pub(super) async fn erase_meetings(
    calls_dir: &Path,
    outbox: &Outbox,
    gate: &PurgeGate,
    orders: &[EraseOrder],
) {
    for order in orders {
        match order {
            EraseOrder::MeetingMedia {
                call_key,
                media_at,
                call_folder,
                drive_folder_id,
                drive_account,
            } => {
                let Some(call_folder) = call_folder else {
                    crate::log::warn(
                        "media_erase.no_call_folder",
                        "a purged meeting's media record names no call folder; its media stays",
                    );
                    continue;
                };
                let folder = calls_dir.join(call_folder.as_str());
                if !erase_meeting(
                    calls_dir,
                    gate,
                    call_key,
                    call_folder,
                    DriveCopyAt {
                        drive_folder_id: drive_folder_id.as_ref(),
                        holder: drive_account.as_ref(),
                    },
                )
                .await
                {
                    continue;
                }
                // The row goes only after the line is queued: a later pass that finds the folder
                // gone knows by the row that this Mac erased it, and reports again.
                if report_erased(outbox, call_key, *media_at)
                    && let Err(error) = gate.queue.forget_erased_job(&folder)
                {
                    crate::log::warn(
                        error.kind(),
                        "the job row of an erased call folder could not be deleted",
                    );
                }
            }
            EraseOrder::Voice { .. } | EraseOrder::StrayStems { .. } | EraseOrder::Unknown => {}
        }
    }
}

/// Where the record says the Drive copy is.
#[derive(Clone, Copy)]
struct DriveCopyAt<'order> {
    drive_folder_id: Option<&'order DriveFileId>,
    holder: Option<&'order GoogleEmail>,
}

/// Erases both copies when this Mac holds or held the call folder. Gives whether both are gone.
/// A Mac that never held the folder leaves the order to the Mac that did: it cannot tell a
/// folder erased from one it never had.
async fn erase_meeting(
    calls_dir: &Path,
    gate: &PurgeGate,
    call_key: &CallKey,
    call_folder: &CallFolderName,
    copy: DriveCopyAt<'_>,
) -> bool {
    // A server fault must not erase another call's folder.
    if lifefs_capture_supervisor::call_key_of_folder(call_folder.as_str()).as_ref()
        != Some(call_key)
    {
        crate::log::warn(
            "media_erase.folder_of_other_call",
            "a purged meeting's call folder name gives another call; its media stays",
        );
        return false;
    }
    let folder = calls_dir.join(call_folder.as_str());
    let job_row = match gate.queue.erase_hold(&folder) {
        Ok(job_row) => job_row,
        Err(refusal) => {
            crate::log::warn(refusal.kind(), "a purged meeting's media is not erased now");
            return false;
        }
    };
    let is_folder_here = std::fs::symlink_metadata(&folder).is_ok();
    match (job_row, is_folder_here) {
        (JobRow::Absent, false) => {
            crate::log::debug(
                "media_erase.not_on_this_mac",
                "a purged meeting's call folder was never on this Mac; another Mac erases it",
            );
            return false;
        }
        (JobRow::Present, _) | (JobRow::Absent, true) => {}
    }
    if let Err(refusal) = gate
        .archive
        .erase(calls_dir, call_folder, copy.drive_folder_id, copy.holder)
        .await
    {
        crate::log::warn(refusal.kind(), "a purged meeting's media is not erased now");
        return false;
    }
    true
}

/// Queues the `media_erased` line. Gives whether it is queued.
fn report_erased(outbox: &Outbox, call_key: &CallKey, media_at: CaptureEnd) -> bool {
    let line = CallAudioLine::MediaErased {
        call_key: call_key.clone(),
        at: media_at,
        reported_at: Timestamp::now(),
    };
    if enqueue_line(outbox, &line) {
        tracing::info!(
            lifecycle.name = "call_media",
            lifecycle.to = "erased",
            "erased a purged meeting's media on the Mac and on Drive"
        );
        true
    } else {
        crate::log::warn(
            "media_erase.report_failed",
            "the media_erased line was not queued; the next check erases again and writes it",
        );
        false
    }
}
