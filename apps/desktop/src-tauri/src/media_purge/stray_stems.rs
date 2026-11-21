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
use lifefs_capture_supervisor::{call_key_of_folder, call_start_of_folder};
use lifefs_core::{CallFolderName, CallKey};

use super::PurgeGate;
use super::erase::EraseOrder;

/// Carries out every stray stems erase in `orders`, one folder after another. The calls folder
/// is read once per pass, whatever the number of orders.
pub(super) async fn erase_stray_stems(calls_dir: &Path, gate: &PurgeGate, orders: &[EraseOrder]) {
    let windows: Vec<(&CallKey, Timestamp, Timestamp)> = orders
        .iter()
        .filter_map(|order| match order {
            EraseOrder::StrayStems {
                call_key,
                capture_from,
                capture_to,
            } => Some((call_key, *capture_from, *capture_to)),
            EraseOrder::MeetingMedia { .. }
            | EraseOrder::Voice { .. }
            | EraseOrder::OldCallLog { .. }
            | EraseOrder::Unknown => None,
        })
        .collect();
    if windows.is_empty() {
        return;
    }
    let dir = calls_dir.to_path_buf();
    let Ok(folders) = tokio::task::spawn_blocking(move || call_folders(&dir)).await else {
        crate::log::error("media_purge.panicked", "the calls folder read panicked");
        return;
    };
    for call_folder in folders {
        let name = call_folder.as_str();
        let (Some(key), Some(start)) = (call_key_of_folder(name), call_start_of_folder(name))
        else {
            continue;
        };
        let is_listed = windows
            .iter()
            .any(|(call_key, from, to)| **call_key == key && *from <= start && start <= *to);
        if is_listed {
            erase_folder(calls_dir, gate, &call_folder).await;
        }
    }
}

/// The names of the folders in `calls_dir`. Empty when it cannot be read.
fn call_folders(calls_dir: &Path) -> Vec<CallFolderName> {
    let Ok(entries) = std::fs::read_dir(calls_dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| CallFolderName::parse(entry.file_name().to_str()?).ok())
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
