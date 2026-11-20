//! The erase of a purged imported meeting's raw call log from the old meeting-capture app's data
//! folder (decision 96). The desktop setting `meeting_capture_folder` names that folder; the
//! erase list names the log as `browser-calls/<file>.jsonl` or `huddles/<file>.jsonl`. A log is
//! deleted only when all of these hold:
//!
//! - The setting names a folder, and the folder exists.
//! - The listed path is exactly one of those two subfolders and one `.jsonl` file name.
//! - The subfolder exists, and its real path, after any symlink, is inside the real data folder.
//! - The log is a regular file, not a symlink.
//!
//! A log that is already gone counts as erased, so a pass whose report failed reports again.
//! The report is `POST /media/old-call-logs/erased`; until it arrives the server lists the log
//! again and the meeting purge waits.

use std::path::Path;

use lifefs_core::MeetingId;
use lifefs_settings::MeetingCaptureFolder;
use serde::Serialize;

use super::erase::EraseOrder;
use crate::server::{ServerClient, ServerError};

/// The data folder's subfolders that hold call logs.
const LOG_FOLDERS: [&str; 2] = ["browser-calls", "huddles"];

/// Carries out every old call log erase in `orders`.
pub(super) async fn erase_old_call_logs(
    data_folder: Option<&MeetingCaptureFolder>,
    server: &ServerClient,
    orders: &[EraseOrder],
) {
    let logs: Vec<(MeetingId, &str)> = orders
        .iter()
        .filter_map(|order| match order {
            EraseOrder::OldCallLog {
                meeting_id,
                input_file,
            } => Some((*meeting_id, input_file.as_str())),
            EraseOrder::MeetingMedia { .. } | EraseOrder::Voice { .. } => None,
        })
        .collect();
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
    for (meeting_id, input_file) in logs {
        if let Err(kind) = erase_log(data_folder.as_path(), input_file) {
            crate::log::warn(kind, "a purged meeting's old call log is not erased now");
            continue;
        }
        if let Err(error) = report_erased(server, meeting_id).await {
            crate::log::warn(
                error.kind(),
                "the erase of an old call log was not reported; the next check reports it",
            );
        }
    }
}

/// Deletes the log, or finds it gone. Gives the `error.kind` that keeps it.
fn erase_log(data_folder: &Path, input_file: &str) -> Result<(), &'static str> {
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
    let real_root = std::fs::canonicalize(data_folder)
        .map_err(|_| "media_erase.meeting_capture_folder_missing")?;
    // A data folder without the log's subfolder is not the app's folder: never report a log gone
    // because the setting names the wrong place.
    let real_log_folder = std::fs::canonicalize(real_root.join(log_folder))
        .map_err(|_| "media_erase.log_folder_missing")?;
    if !real_log_folder.starts_with(&real_root) || !real_log_folder.is_dir() {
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
