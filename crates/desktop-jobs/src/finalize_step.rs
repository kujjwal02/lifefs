//! The finalize step: the call folder's stems and video become one `call.mp4`, and the server
//! learns which files the call has. No stem is deleted here.

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallFolderName, MediaManifest};
use lifefs_outbox::Outbox;

use crate::error::DesktopJobError;
use crate::queue::ClaimedJob;
use crate::step_record::{save_record, saved_record};
use crate::transcribe::enqueue_line;

/// The manifest of a finalized call, as `call_finalize` returned it.
const MANIFEST_FILE_NAME: &str = "media-manifest.json";

/// Finalizes the call folder once and writes the `MediaFinalized` line. A folder that holds the
/// manifest is not finalized again: the mux of a long call takes minutes.
///
/// `capture_ended_at` is the line's `at`, so a run that starts over writes the same line id.
///
/// # Errors
///
/// Returns `FolderNotUtf8` or `FolderName` for a folder with no usable name, `Finalize` when the stems cannot be mixed or muxed, `WriteFile` for the manifest, or
/// `Outbox`.
pub(crate) fn finalize_call(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture_ended_at: Timestamp,
) -> Result<MediaManifest, DesktopJobError> {
    let manifest =
        if let Some(manifest) = saved_record::<MediaManifest>(&job.folder, MANIFEST_FILE_NAME) {
            manifest
        } else {
            let manifest = call_finalize::finalize_folder(&job.folder)?;
            save_record(&job.folder, MANIFEST_FILE_NAME, &manifest)?;
            manifest
        };
    let folder_name = job
        .folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DesktopJobError::FolderNotUtf8 {
            path: job.folder.clone(),
        })?;
    let line = CallAudioLine::MediaFinalized {
        call_key: job.call_key.clone(),
        at: capture_ended_at,
        manifest: manifest.clone(),
        call_folder: Some(CallFolderName::parse(folder_name)?),
    };
    enqueue_line(outbox, &line, capture_ended_at)?;
    Ok(manifest)
}
