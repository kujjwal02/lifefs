//! The purge of deleted meetings (decision 65): 30 days after a delete, the note file, the
//! exports and the imported notes go from disk, the store erases the content, and the media
//! module erases the call's media. An imported meeting also waits for the desktop to delete its
//! raw call log from the old meeting-capture app's data folder (decision 96). Call folders that
//! no media record names are listed for the desktop by the call's capture window when the
//! meeting is purged, and the purge does not wait for them (decision 97). The pipeline sweep
//! runs [`purge_due`] on each pass. The store names the one step each meeting is at, so the
//! order lives in its `MeetingErasure`; a sweep runs that step and the next sweep runs the next
//! one. Each step can run again after a crash: a missing file is no error, and the store
//! refuses a step the state does not take.

use std::path::{Component, Path, PathBuf};

use jiff::SignedDuration;
use lifefs_core::{CallId, MeetingId};
use lifefs_projector::{OwnedFileErasure, erase_file, erase_owned_file};
use lifefs_settings::{Settings, SettingsService};
use lifefs_store::{
    DueMeetingPurge, ImportedNote, MediaGone, MeetingPurge, MeetingPurgeStep, StepWait, Store,
};

use crate::call_port::CallStoreError;

/// Deleted meetings one sweep moves on; a larger backlog finishes on later sweeps.
const MAX_PURGES_PER_SWEEP: u32 = 20;

/// A step due this long is stuck: a file the purge cannot delete, the desktop not deleting the
/// media, or Drive out of reach. The purge then warns once a day for the meeting.
const STUCK_STEP_DAYS: i64 = 7;

/// meeting-capture's vault folder when its settings named none: the importer's rule.
const MC_DEFAULT_VAULT: &str = "knowledge";

/// What the media module did with a deleted meeting's media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaErasure {
    /// Every copy is gone: the files on the Mac and the archive on Drive.
    Erased,
    /// The call has no media record.
    NoMedia,
    /// The erase is asked for and not finished, such as while the desktop has not deleted
    /// the files. The purge asks again on the next sweep.
    Pending,
}

/// The media module's side of the purge. The media module owns `call_media`, the desktop's
/// erase and the Drive copy, so the purge reaches the media only through this port. Its
/// implementation is in `media::meeting_erase`.
#[async_trait::async_trait]
pub trait DeletedMeetingMedia: Send + Sync + 'static {
    /// Erases every copy of the call's media, or reports how far the erase is. Called on every
    /// sweep until it returns `Erased` or `NoMedia`, so it must be safe to call again.
    async fn erase_deleted_meeting_media(
        &self,
        call: CallId,
    ) -> Result<MediaErasure, CallStoreError>;
}

/// Hides or erases the call audio lines that reached deleted meetings since the last sweep,
/// then runs the due step of every deleted meeting whose purge is due, up to the sweep cap. A
/// failure for one meeting is logged and leaves the others to run.
pub async fn purge_due(
    store: &Store,
    media: &dyn DeletedMeetingMedia,
    settings: &SettingsService<Store>,
) {
    // Call audio lines keep arriving after a call ends, and so after a delete.
    if let Err(error) = store.cover_late_call_audio(MAX_PURGES_PER_SWEEP).await {
        log_failed(None, CallStoreError::from(error).kind());
    }
    let due = match store.due_meeting_purges(MAX_PURGES_PER_SWEEP).await {
        Ok(due) => due,
        Err(error) => return log_failed(None, CallStoreError::from(error).kind()),
    };
    for purge in due {
        let DueMeetingPurge {
            meeting,
            step,
            wait,
        } = match purge {
            Ok(purge) => purge,
            Err(error) => {
                log_failed(None, CallStoreError::from(error).kind());
                continue;
            }
        };
        warn_when_stuck(meeting, wait);
        match step {
            MeetingPurgeStep::EraseContent {
                files,
                imported_notes,
            } => {
                erase_content(store, settings, meeting, &files, &imported_notes).await;
            }
            MeetingPurgeStep::EraseMedia { call } => erase_media(store, media, meeting, call).await,
        }
    }
}

/// The files first: the store forgets their paths when it erases the content.
async fn erase_content(
    store: &Store,
    settings: &SettingsService<Store>,
    meeting: MeetingId,
    files: &[String],
    imported_notes: &[ImportedNote],
) {
    if !imported_notes.is_empty() {
        let Ok(settings) = settings.settings().await else {
            return log_failed(Some(meeting), "settings_unreadable");
        };
        let Some(vault) = mc_vault_dir(&settings) else {
            return log_failed(Some(meeting), "home_folder_unknown");
        };
        for note in imported_notes {
            let Some(path) = in_vault(&vault, &note.path) else {
                return log_failed(Some(meeting), "imported_note_path_invalid");
            };
            match erase_owned_file(&path, &note.known_sha256s) {
                Ok(OwnedFileErasure::Erased | OwnedFileErasure::Missing) => {}
                Ok(OwnedFileErasure::NotOurs) => log_imported_note_kept(meeting),
                Err(_) => return log_failed(Some(meeting), "note_file_not_erased"),
            }
        }
    }
    for path in files {
        if erase_file(&PathBuf::from(path)).is_err() {
            return log_failed(Some(meeting), "note_file_not_erased");
        }
    }
    match store.erase_meeting_content(meeting).await {
        Ok(erasure) => log_content_erased(meeting, erasure.erased_observations),
        Err(error) => log_failed(Some(meeting), CallStoreError::from(error).kind()),
    }
}

async fn erase_media(
    store: &Store,
    media: &dyn DeletedMeetingMedia,
    meeting: MeetingId,
    call: Option<CallId>,
) {
    let erasure = match call {
        None => MediaErasure::NoMedia,
        Some(call) => match media.erase_deleted_meeting_media(call).await {
            Ok(erasure) => erasure,
            Err(error) => return log_failed(Some(meeting), error.kind()),
        },
    };
    let gone = match erasure {
        // `warn_when_stuck` speaks for a wait that lasts.
        MediaErasure::Pending => return,
        MediaErasure::Erased => MediaGone::Erased,
        MediaErasure::NoMedia => MediaGone::NoMedia,
    };
    match store.mark_meeting_purged(meeting, gone).await {
        Ok(MeetingPurge::Purged) => log_purged(meeting),
        Ok(MeetingPurge::PurgedFoldersKept) => {
            log_purged(meeting);
            tracing::warn!(
                meeting.id = %meeting,
                error.kind = "meeting_purge.stray_window_empty",
                "a purged meeting's capture window lies inside its neighbouring calls; its call \
                 folders stay"
            );
        }
        // `warn_when_stuck` speaks for a wait that lasts.
        Ok(MeetingPurge::WaitsForOldCallLog) => {}
        Err(error) => log_failed(Some(meeting), CallStoreError::from(error).kind()),
    }
}

/// The vault folder meeting-capture wrote imported notes under. `None` when the settings name
/// none and the home folder is unknown.
fn mc_vault_dir(settings: &Settings) -> Option<PathBuf> {
    if let Some(vault) = &settings.vault_dir {
        return Some(vault.clone());
    }
    std::env::home_dir().map(|home| home.join(MC_DEFAULT_VAULT))
}

/// The stored vault-relative note path under `vault`. `None` for a path that could leave it.
fn in_vault(vault: &Path, note: &str) -> Option<PathBuf> {
    let relative = Path::new(note);
    let stays_inside = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    (stays_inside && !note.is_empty()).then(|| vault.join(relative))
}

/// The stuck-purge check: once a step has been due for a week, a warning each day it stays due.
/// A warning goes out on the first sweep past each whole day, by the database clock.
fn warn_when_stuck(meeting: MeetingId, wait: StepWait) {
    let days = |waited: SignedDuration| waited.as_hours() / 24;
    let wait_days = days(wait.waited);
    let is_new_day = wait
        .waited_at_last_try
        .is_none_or(|last| days(last) < wait_days);
    if wait_days >= STUCK_STEP_DAYS && is_new_day {
        tracing::warn!(
            meeting.id = %meeting,
            meeting.purge_step_wait_days = wait_days,
            lifecycle.name = "meeting_erasure",
            "deleted meeting's purge step is stuck"
        );
    }
}

fn log_imported_note_kept(meeting: MeetingId) {
    tracing::info!(
        meeting.id = %meeting,
        lifecycle.name = "meeting_erasure",
        "imported note changed since the import; the purge leaves the file"
    );
}

fn log_content_erased(meeting: MeetingId, erased_observations: u64) {
    tracing::info!(
        meeting.id = %meeting,
        meeting.erased_observations = erased_observations,
        lifecycle.name = "meeting_erasure",
        lifecycle.to = "content_erased",
        "deleted meeting's content erased"
    );
}

fn log_purged(meeting: MeetingId) {
    tracing::info!(
        meeting.id = %meeting,
        lifecycle.name = "meeting_erasure",
        lifecycle.to = "purged",
        "deleted meeting purged"
    );
}

fn log_failed(meeting: Option<MeetingId>, kind: &'static str) {
    tracing::warn!(
        meeting.id = meeting.map(tracing::field::display),
        error.kind = kind,
        "meeting purge step failed; the next sweep tries again"
    );
}
