//! The erase of a purged meeting's call folders that no media record names (decision 97): the
//! stems of a call that never finalized, and a second capture of a call. The server lists the
//! call's key and capture window on every poll, and the meeting purge does not wait for a Mac.
//! A call folder is erased only when all of these hold:
//!
//! - The folder's name gives the order's call key and a start inside the window.
//! - The folder's desktop job is not queued, running or waiting for a retry.
//!
//! The folder goes through `lifefs_media_archive::erase_call_media`, with the Drive folder its
//! archive receipt names, if any. No line is sent; a later pass finds no folder.

use std::path::Path;

use jiff::Timestamp;
use lifefs_capture_supervisor::call_start_of_folder;
use lifefs_core::{CallFolderName, CallKey};

use super::PurgeGate;
use super::erase::EraseOrder;
use super::folder_match::folders_of_key;

/// Carries out every stray stems erase in `orders`, one folder after another.
pub(super) async fn erase_stray_stems(calls_dir: &Path, gate: &PurgeGate, orders: &[EraseOrder]) {
    for order in orders {
        match order {
            EraseOrder::StrayStems {
                call_key,
                capture_from,
                capture_to,
            } => {
                for call_folder in
                    folders_in_window(calls_dir, call_key, *capture_from, *capture_to)
                {
                    erase_folder(calls_dir, gate, &call_folder).await;
                }
            }
            EraseOrder::MeetingMedia { .. }
            | EraseOrder::Voice { .. }
            | EraseOrder::OldCallLog { .. } => {}
        }
    }
}

/// The call folders of `call_key` on this Mac whose start is from `from` to `to`.
fn folders_in_window(
    calls_dir: &Path,
    call_key: &CallKey,
    from: Timestamp,
    to: Timestamp,
) -> Vec<CallFolderName> {
    folders_of_key(calls_dir, call_key)
        .into_iter()
        .filter_map(|name| CallFolderName::parse(name.to_str()?).ok())
        .filter(|name| {
            call_start_of_folder(name.as_str()).is_some_and(|start| from <= start && start <= to)
        })
        .collect()
}

async fn erase_folder(calls_dir: &Path, gate: &PurgeGate, call_folder: &CallFolderName) {
    let folder = calls_dir.join(call_folder.as_str());
    if let Err(refusal) = gate.queue.erase_hold(&folder) {
        crate::log::warn(
            refusal.kind(),
            "a purged meeting's unrecorded call folder is not erased now",
        );
        return;
    }
    if let Err(refusal) = gate.archive.erase_unrecorded(calls_dir, call_folder).await {
        crate::log::warn(
            refusal.kind(),
            "a purged meeting's unrecorded call folder is not erased now",
        );
        return;
    }
    tracing::info!(
        lifecycle.name = "call_media",
        "erased a purged meeting's call folder that no media record names"
    );
    if let Err(error) = gate.queue.forget_erased_job(&folder) {
        crate::log::warn(
            error.kind(),
            "the job row of an erased call folder could not be deleted",
        );
    }
}
