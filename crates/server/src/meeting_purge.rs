//! The purge of deleted meetings (decision 65): 30 days after a delete, the note file and the
//! exports go from disk, the store erases the content, and the media module erases the call's
//! media. The pipeline sweep runs [`purge_due`] on each pass. Each step can run again after a
//! crash: a missing file is no error, and the store refuses a step the state does not take.

use std::path::Path;

use lifefs_core::{CallId, MeetingId};
use lifefs_projector::erase_file;
use lifefs_store::{DueMeetingPurge, MeetingPurgeStep, Store};

use crate::call_port::CallStoreError;
use crate::postgres_store::PostgresStore;

/// Deleted meetings one sweep moves on; a larger backlog finishes on later sweeps.
const MAX_PURGES_PER_SWEEP: u32 = 20;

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
pub async fn purge_due(store: &Store, media: &dyn DeletedMeetingMedia) {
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
            MeetingPurgeStep::EraseContent { files, call } => {
                if erase_content(store, meeting, &files).await {
                    erase_media(store, media, meeting, call).await;
                }
            }
            MeetingPurgeStep::EraseMedia { call } => {
                erase_media(store, media, meeting, call).await;
            }
        }
    }
}

/// The files first: the store forgets their paths when it erases the content. Returns whether
/// the content is erased.
async fn erase_content(store: &Store, meeting: MeetingId, files: &[String]) -> bool {
    for file in files {
        if erase_file(Path::new(file)).is_err() {
            log_failed(Some(meeting), "note_file_not_erased");
            return false;
        }
    }
    match store.erase_meeting_content(meeting).await {
        Ok(erasure) => {
            log_content_erased(meeting, erasure.erased_observations);
            true
        }
        Err(error) => {
            log_failed(Some(meeting), CallStoreError::from(error).kind());
            false
        }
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
    match erasure {
        MediaErasure::Pending => {}
        MediaErasure::Erased | MediaErasure::NoMedia => {
            match store.mark_meeting_purged(meeting).await {
                Ok(()) => log_purged(meeting),
                Err(error) => log_failed(Some(meeting), CallStoreError::from(error).kind()),
            }
        }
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
