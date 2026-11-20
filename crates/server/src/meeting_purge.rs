//! The purge of deleted meetings (decision 65): 30 days after a delete, the note file, the
//! exports and the imported notes go from disk, the store erases the content, and the media
//! module erases the call's media. The pipeline sweep runs [`purge_due`] on each pass. The store
//! names the one step each meeting is at, so the order lives in its `MeetingErasure`; a sweep
//! runs that step and the next sweep runs the next one. Each step can run again after a crash: a
//! missing file is no error, and the store refuses a step the state does not take.

use std::path::{Component, Path, PathBuf};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallId, MeetingId};
use lifefs_projector::erase_file;
use lifefs_settings::{Settings, SettingsService};
use lifefs_store::{DueMeetingPurge, MediaGone, MeetingPurgeStep, Store};

use crate::call_port::CallStoreError;
use crate::postgres_store::PostgresStore;

/// Deleted meetings one sweep moves on; a larger backlog finishes on later sweeps.
const MAX_PURGES_PER_SWEEP: u32 = 20;

/// A media erase that has waited this long is stuck: the desktop has not deleted the files, or
/// the media module cannot reach Drive. Each sweep then logs a warning for the meeting.
const MEDIA_WAIT_WARN_DAYS: i64 = 7;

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
/// delete and the Drive copy, so the purge reaches the media only through this port.
#[async_trait::async_trait]
pub trait DeletedMeetingMedia: Send + Sync + 'static {
    /// Erases every copy of the call's media, or reports how far the erase is. Called on every
    /// sweep until it returns `Erased` or `NoMedia`, so it must be safe to call again.
    async fn erase_deleted_meeting_media(
        &self,
        call: CallId,
    ) -> Result<MediaErasure, CallStoreError>;
}

/// The media module has no erase for a deleted meeting's media yet, so a call with media stays
/// `Pending` and its meeting stays `ContentErased`. A meeting with no media record purges.
#[async_trait::async_trait]
impl DeletedMeetingMedia for PostgresStore {
    async fn erase_deleted_meeting_media(
        &self,
        call: CallId,
    ) -> Result<MediaErasure, CallStoreError> {
        Ok(match self.0.call_media(call).await? {
            None => MediaErasure::NoMedia,
            Some(_) => MediaErasure::Pending,
        })
    }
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
    for DueMeetingPurge { meeting, step } in due {
        match step {
            MeetingPurgeStep::EraseContent {
                files,
                imported_notes,
            } => {
                erase_content(store, settings, meeting, &files, &imported_notes).await;
            }
            MeetingPurgeStep::EraseMedia {
                call,
                content_erased_at,
            } => erase_media(store, media, meeting, call, content_erased_at).await,
        }
    }
}

/// The files first: the store forgets their paths when it erases the content.
async fn erase_content(
    store: &Store,
    settings: &SettingsService<Store>,
    meeting: MeetingId,
    files: &[String],
    imported_notes: &[String],
) {
    let mut paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    if !imported_notes.is_empty() {
        let Ok(settings) = settings.settings().await else {
            return log_failed(Some(meeting), "settings_unreadable");
        };
        let Some(vault) = mc_vault_dir(&settings) else {
            return log_failed(Some(meeting), "home_folder_unknown");
        };
        for note in imported_notes {
            let Some(path) = in_vault(&vault, note) else {
                return log_failed(Some(meeting), "imported_note_path_invalid");
            };
            paths.push(path);
        }
    }
    for path in &paths {
        if erase_file(path).is_err() {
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
    content_erased_at: Timestamp,
) {
    let erasure = match call {
        None => MediaErasure::NoMedia,
        Some(call) => match media.erase_deleted_meeting_media(call).await {
            Ok(erasure) => erasure,
            Err(error) => return log_failed(Some(meeting), error.kind()),
        },
    };
    let gone = match erasure {
        MediaErasure::Pending => return check_media_wait(meeting, content_erased_at),
        MediaErasure::Erased => MediaGone::Erased,
        MediaErasure::NoMedia => MediaGone::NoMedia,
    };
    match store.mark_meeting_purged(meeting, gone).await {
        Ok(()) => log_purged(meeting),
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

/// The stuck-purge check: a media erase pending for a week or more gets a warning each sweep.
fn check_media_wait(meeting: MeetingId, content_erased_at: Timestamp) {
    let waited = Timestamp::now().duration_since(content_erased_at);
    let wait_days = waited.as_hours() / 24;
    if waited >= SignedDuration::from_hours(24 * MEDIA_WAIT_WARN_DAYS) {
        tracing::warn!(
            meeting.id = %meeting,
            meeting.media_wait_days = wait_days,
            lifecycle.name = "meeting_erasure",
            "deleted meeting's media erase is stuck"
        );
    }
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
