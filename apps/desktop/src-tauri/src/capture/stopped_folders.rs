//! Queues the transcription job of each stopped call folder, and keeps a folder the queue
//! refused until a later try takes it.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use lifefs_core::CallKey;

use super::CaptureDriver;

impl CaptureDriver {
    /// Queues a job for every call folder on disk. A quit, a crash or a dropped report can leave
    /// a stopped call with no job, and the queue ignores a folder it already has.
    pub(super) fn enqueue_stopped_folders(&self, call_media: &Path) {
        let Ok(folders) = std::fs::read_dir(call_media) else {
            crate::log::warn(
                "capture.call_media_unread",
                "could not list the call folders, so a stopped call may lack its job",
            );
            return;
        };
        for folder in folders.flatten().map(|entry| entry.path()) {
            let call_key = folder
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(call_key_of_folder);
            match call_key {
                // A folder with no WAV file has no audio to transcribe.
                Some(call_key) if has_wav_file(&folder) => self.enqueue(call_key, folder),
                Some(_) | None => {}
            }
        }
    }

    /// Queues the folder's job. A folder the queue refuses is kept for the next reconcile.
    pub(super) fn enqueue(&self, call_key: CallKey, folder: PathBuf) {
        match self.job_queue.enqueue_call_media(&call_key, &folder) {
            Ok(()) => tracing::info!("queued a call's audio for transcription"),
            Err(error) => {
                log_refused_folder(&error);
                self.unqueued_folders
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((call_key, folder));
            }
        }
    }

    /// Tries each refused folder again. The first refusal is logged; a repeat is silent, so a
    /// broken queue does not write two log lines a second.
    pub(super) fn retry_unqueued_folders(&self) {
        let mut unqueued = self
            .unqueued_folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        unqueued.retain(|(call_key, folder)| {
            let is_queued = self.job_queue.enqueue_call_media(call_key, folder).is_ok();
            if is_queued {
                tracing::info!("queued a call's audio for transcription after a retry");
            }
            !is_queued
        });
    }
}

/// The call key of a call folder. `Supervisor::start` names the folder `{call_key}-{started_at}`
/// with the start as `%Y%m%dT%H%M%SZ`. A call key may hold `-`, so the split is at the last one.
fn call_key_of_folder(folder_name: &str) -> Option<CallKey> {
    let (call_key, started_at) = folder_name.rsplit_once('-')?;
    let is_start_time = started_at.len() == 16
        && started_at
            .bytes()
            .enumerate()
            .all(|(index, byte)| match index {
                8 => byte == b'T',
                15 => byte == b'Z',
                _ => byte.is_ascii_digit(),
            });
    if !is_start_time {
        return None;
    }
    CallKey::parse(call_key).ok()
}

fn log_refused_folder(error: &dyn std::fmt::Display) {
    tracing::error!(
        exception.message = %error,
        "could not queue a call's audio for transcription; trying again"
    );
}

fn has_wav_file(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|files| {
        files.flatten().any(|file| {
            file.path()
                .extension()
                .is_some_and(|extension| extension == "wav")
        })
    })
}
