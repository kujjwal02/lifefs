//! The erase of a purged imported meeting's raw call log from the old meeting-capture app's data
//! folder (decision 96). The desktop setting `meeting_capture_folder` names that folder; the
//! erase list names the log as `browser-calls/<file>.jsonl` or `huddles/<file>.jsonl`. A log is
//! deleted only when all of these hold:
//!
//! - The setting names a folder, and the folder holds the old app's job store, `jobs.sqlite`.
//! - The listed path is exactly one of those two subfolders and one `.jsonl` file name.
//! - The subfolder exists, and its real path, after any symlink, is inside the real data folder.
//! - The log is a regular file, not a symlink.
//!
//! Once those hold, a log that is gone counts as erased, whether the owner deleted it or an
//! earlier pass did and its report was lost. A folder without the job store is not the old
//! app's, so a missing log there is never reported: every log of the pass waits and the pass
//! warns. The report is `POST /media/old-call-logs/erased`; until it arrives the server lists
//! the log again and the meeting purge waits.

use std::path::{Path, PathBuf};

use lifefs_core::MeetingId;
use lifefs_settings::MeetingCaptureFolder;
use serde::Serialize;

use super::erase::EraseOrder;
use crate::server::{ServerClient, ServerError};

/// The data folder's subfolders that hold call logs.
const LOG_FOLDERS: [&str; 2] = ["browser-calls", "huddles"];

/// The old app's job store. The app creates it at its first launch and keeps it for its whole
/// life, and nothing else writes that name next to `browser-calls` and `huddles`, so a folder
/// that holds it is the app's data folder or a full copy of it.
pub(crate) const OLD_APP_JOB_STORE: &str = "jobs.sqlite";

/// Carries out every old call log erase in `orders`.
pub(super) async fn erase_old_call_logs(
    data_folder: Option<&MeetingCaptureFolder>,
    server: &ServerClient,
    orders: &[EraseOrder],
) {
    let logs = listed_logs(orders);
    if logs.is_empty() {
        return;
    }
    let Some(data_folder) = data_folder else {
        crate::log::warn(
            "media_erase.meeting_capture_folder_unset",
            "a purged meeting's old call log waits: the meeting_capture_folder setting is not set",
        );
        return;
    };
    let root = data_folder.as_path().to_path_buf();
    let checked = tokio::task::spawn_blocking(move || old_app_folder(&root)).await;
    let real_root = match checked {
        Ok(Ok(real_root)) => real_root,
        Ok(Err(refusal)) => {
            crate::log::warn(
                refusal.kind(),
                "a purged meeting's old call log waits: the setting names no old app folder",
            );
            return;
        }
        Err(_) => {
            crate::log::error("media_purge.panicked", "the old call log erase panicked");
            return;
        }
    };
    for (meeting_id, input_file) in logs {
        let (root, input_file) = (real_root.clone(), input_file.to_owned());
        match tokio::task::spawn_blocking(move || erase_log(&root, &input_file)).await {
            Ok(Ok(())) => {}
            Ok(Err(kind)) => {
                crate::log::warn(kind, "a purged meeting's old call log is not erased now");
                continue;
            }
            Err(_) => {
                crate::log::error("media_purge.panicked", "the old call log erase panicked");
                continue;
            }
        }
        if let Err(error) = report_erased(server, meeting_id).await {
            crate::log::warn(
                error.kind(),
                "the erase of an old call log was not reported; the next check reports it",
            );
        }
    }
}

/// The old call logs `orders` lists.
fn listed_logs(orders: &[EraseOrder]) -> Vec<(MeetingId, &str)> {
    orders
        .iter()
        .filter_map(|order| match order {
            EraseOrder::OldCallLog {
                meeting_id,
                input_file,
            } => Some((*meeting_id, input_file.as_str())),
            EraseOrder::MeetingMedia { .. }
            | EraseOrder::Voice { .. }
            | EraseOrder::StrayStems { .. }
            | EraseOrder::Unknown => None,
        })
        .collect()
}

/// Why a folder is not the old app's data folder. The purge logs it; Settings refuses the pick.
#[derive(Debug, Clone, Copy)]
pub(crate) enum NotOldAppFolder {
    /// The folder is gone or cannot be read.
    Unreadable,
    /// The folder holds no job store as a regular file it can read.
    NoJobStore,
}

impl NotOldAppFolder {
    /// The `error.kind` of the purge's warning.
    const fn kind(self) -> &'static str {
        match self {
            Self::Unreadable => "media_erase.meeting_capture_folder_missing",
            Self::NoJobStore => "media_erase.not_old_app_folder",
        }
    }
}

/// The real path of the data folder, once it holds the old app's job store as a regular file.
pub(crate) fn old_app_folder(data_folder: &Path) -> Result<PathBuf, NotOldAppFolder> {
    let real_root = std::fs::canonicalize(data_folder).map_err(|_| NotOldAppFolder::Unreadable)?;
    match std::fs::symlink_metadata(real_root.join(OLD_APP_JOB_STORE)) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(real_root),
        Ok(_) | Err(_) => Err(NotOldAppFolder::NoJobStore),
    }
}

/// Deletes the log, or finds it gone, under `real_root`, the checked data folder. Gives the
/// `error.kind` that keeps the log.
fn erase_log(real_root: &Path, input_file: &str) -> Result<(), &'static str> {
    let Some((log_folder, file_name)) = input_file.split_once('/') else {
        return Err("media_erase.log_path_invalid");
    };
    // The importer stores the name as the old app wrote it, so the case must match exactly.
    let is_log_name = Path::new(file_name)
        .extension()
        .is_some_and(|extension| extension == "jsonl")
        && !file_name.starts_with('.')
        && !file_name.contains(['/', '\\', '\0']);
    if !LOG_FOLDERS.contains(&log_folder) || !is_log_name {
        return Err("media_erase.log_path_invalid");
    }
    let real_log_folder = match std::fs::canonicalize(real_root.join(log_folder)) {
        Ok(real_log_folder) => real_log_folder,
        // The owner removed the whole subfolder, and the log with it.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("media_erase.log_unreadable"),
    };
    if !real_log_folder.starts_with(real_root) || !real_log_folder.is_dir() {
        return Err("media_erase.log_folder_outside");
    }
    let log = real_log_folder.join(file_name);
    match std::fs::symlink_metadata(&log) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("media_erase.log_unreadable"),
        Ok(metadata) if !metadata.file_type().is_file() => Err("media_erase.log_not_a_file"),
        Ok(_) => match std::fs::remove_file(&log) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err("media_erase.log_delete_failed")
            }
            Ok(()) | Err(_) => Ok(()),
        },
    }
}

/// The body of `POST /media/old-call-logs/erased`.
#[derive(Serialize)]
struct OldCallLogErased {
    meeting_id: MeetingId,
}

async fn report_erased(server: &ServerClient, meeting_id: MeetingId) -> Result<(), ServerError> {
    let request = server
        .request(reqwest::Method::POST, "/media/old-call-logs/erased")?
        .json(&OldCallLogErased { meeting_id });
    ServerClient::send(request).await?;
    tracing::info!(
        meeting.id = %meeting_id,
        "deleted a purged meeting's old call log"
    );
    Ok(())
}
