//! The call folders of the desktop app's calls folder, and the two records a job leaves in each
//! that the Drive commands read: the finalize manifest and the archive receipt. The desktop job
//! host writes the same files, so a run of this CLI and a run of the host agree.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use lifefs_core::{CallId, MediaManifest, MeetingId};
use lifefs_media_archive::ArchiveReceipt;
use lifefs_store::Store;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::registry::Context;

/// The manifest of a finalized call, as `call_finalize` returned it.
const MANIFEST_FILE_NAME: &str = "media-manifest.json";
/// What Drive holds of the call, as `archive_call` returned it.
const RECEIPT_FILE_NAME: &str = "archive-receipt.json";

/// Every call folder under `calls_dir`, by name.
///
/// # Errors
/// When the calls folder cannot be read.
pub(crate) fn all(calls_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    let entries = std::fs::read_dir(calls_dir)
        .with_context(|| format!("could not read the calls folder {}", calls_dir.display()))?;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            folders.push(entry.path());
        }
    }
    folders.sort();
    Ok(folders)
}

/// The folder a command's `call` argument names: a folder name under `calls_dir`, or a meeting
/// id whose call's media record names the folder.
///
/// # Errors
/// When the name leaves `calls_dir`, no such folder exists, or the meeting has no call folder.
pub(crate) async fn resolve(context: &Context, call: &str) -> anyhow::Result<PathBuf> {
    let calls_dir = &context.config.calls_dir;
    let name = if let Ok(meeting) = call.parse::<MeetingId>() {
        folder_name_of_meeting(&context.store().await?, meeting).await?
    } else {
        call.to_owned()
    };
    // One plain name: a separator or `..` would reach outside the calls folder.
    let mut parts = Path::new(&name).components();
    let is_plain_name = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    anyhow::ensure!(is_plain_name, "{name:?} is not a call folder name");
    let folder = calls_dir.join(&name);
    anyhow::ensure!(
        folder.is_dir(),
        "no call folder {name} in {}",
        calls_dir.display()
    );
    Ok(folder)
}

async fn folder_name_of_meeting(store: &Store, meeting: MeetingId) -> anyhow::Result<String> {
    let call: CallId = lifefs_store::call_audio::call_of_meeting(store, meeting)
        .await?
        .with_context(|| format!("meeting {meeting} has no call"))?;
    let record = store
        .call_media(call)
        .await?
        .with_context(|| format!("meeting {meeting}'s call has no media record"))?;
    let folder = record
        .call_folder
        .with_context(|| format!("meeting {meeting}'s media record names no call folder"))?;
    Ok(folder.as_str().to_owned())
}

pub(crate) fn name_of(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// `None` while the call is not finalized.
///
/// # Errors
/// When the file exists and is not a manifest.
pub(crate) fn manifest(folder: &Path) -> anyhow::Result<Option<MediaManifest>> {
    read_record(folder, MANIFEST_FILE_NAME)
}

/// `None` while no archive run has finished.
///
/// # Errors
/// When the file exists and is not a receipt.
pub(crate) fn receipt(folder: &Path) -> anyhow::Result<Option<ArchiveReceipt>> {
    read_record(folder, RECEIPT_FILE_NAME)
}

fn read_record<Record: DeserializeOwned>(
    folder: &Path,
    file_name: &str,
) -> anyhow::Result<Option<Record>> {
    let path = folder.join(file_name);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("could not read {}", path.display()));
        }
    };
    // The parser's message can quote the record, so it stays out of the error.
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| anyhow::anyhow!("{} is not valid: {:?}", path.display(), error.classify()))
}

/// Saves the receipt so a power cut leaves no receipt or the whole one, as the job host does.
///
/// # Errors
/// When the file cannot be written or synced.
pub(crate) fn save_receipt(folder: &Path, receipt: &ArchiveReceipt) -> anyhow::Result<()> {
    save_record(folder, RECEIPT_FILE_NAME, receipt)
}

fn save_record<Record: Serialize>(
    folder: &Path,
    file_name: &str,
    record: &Record,
) -> anyhow::Result<()> {
    let text = serde_json::to_string(record)?;
    let path = folder.join(file_name);
    let partial_path = folder.join(format!("{file_name}.partial"));
    let mut partial = std::fs::File::create(&partial_path)
        .with_context(|| format!("could not write {}", partial_path.display()))?;
    partial
        .write_all(text.as_bytes())
        .and_then(|()| partial.sync_all())
        .with_context(|| format!("could not write {}", partial_path.display()))?;
    drop(partial);
    std::fs::rename(&partial_path, &path)
        .with_context(|| format!("could not write {}", path.display()))?;
    std::fs::File::open(folder)
        .and_then(|directory| directory.sync_all())
        .with_context(|| format!("could not sync {}", folder.display()))
}
