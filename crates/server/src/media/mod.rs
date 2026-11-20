//! Call media on the server: one record per call, its manifest, and the purge mark.
//!
//! The media files stay on the Mac. The server holds the record
//! (`lifefs_store::call_media`), which moves only through `lifefs_core::call_media::step`:
//! the desktop's `media_finalized`, `media_archived` and `media_purged` lines move it at
//! intake, and [`purge_job`] marks a record due for purge. The server never deletes a file;
//! the desktop deletes only what `GET /media/purge-due` lists.

pub mod purge_job;
pub(crate) mod routes;

pub use lifefs_store::call_media::{
    CallMediaRecord, LocalFiles, MediaLineChange, MediaReplay, PurgeSweep,
};

use lifefs_core::call_media::{CallMedia, CallMediaError};

use crate::call_port::{CallId, CallStoreError};
use crate::postgres_store::PostgresStore;

/// What the media routes and the purge job need from the store.
#[async_trait::async_trait]
pub trait MediaStore: Send + Sync + 'static {
    /// The call's media record. `None` when the desktop reported no finalized media.
    async fn call_media(&self, id: CallId) -> Result<Option<CallMediaRecord>, CallStoreError>;

    /// Marks every record `Archived` whose capture ended `retention_days` ago as due for purge.
    async fn mark_media_purge_due(&self, retention_days: u32)
    -> Result<PurgeSweep, CallStoreError>;

    /// The records marked due whose delete the desktop has not reported.
    async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError>;

    /// Applies again every stored media line its record has not taken.
    async fn replay_media_lines(&self) -> Result<MediaReplay, CallStoreError>;
}

#[async_trait::async_trait]
impl MediaStore for PostgresStore {
    async fn call_media(&self, id: CallId) -> Result<Option<CallMediaRecord>, CallStoreError> {
        self.0.call_media(id).await.map_err(CallStoreError::from)
    }

    async fn mark_media_purge_due(
        &self,
        retention_days: u32,
    ) -> Result<PurgeSweep, CallStoreError> {
        self.0
            .mark_media_purge_due(retention_days)
            .await
            .map_err(CallStoreError::from)
    }

    async fn media_purge_due(&self) -> Result<Vec<CallMediaRecord>, CallStoreError> {
        self.0.media_purge_due().await.map_err(CallStoreError::from)
    }

    async fn replay_media_lines(&self) -> Result<MediaReplay, CallStoreError> {
        self.0
            .replay_media_lines()
            .await
            .map_err(CallStoreError::from)
    }
}

/// Logs what a stored call-audio line did to its call's media record. No field holds a file
/// name or a call key.
pub fn log_line_change(change: MediaLineChange) {
    // One tracing call per function: each macro expansion counts toward the cognitive
    // complexity lint.
    match change {
        MediaLineChange::NotDue => {}
        MediaLineChange::Moved(state) => log_moved(state),
        MediaLineChange::DeleteReported => log_delete_reported(),
        MediaLineChange::NoCall => log_no_call(),
        MediaLineChange::NoRecord => log_no_record(),
        MediaLineChange::Refused(refusal) => log_refused(refusal),
        MediaLineChange::BadDriveFolderId => log_bad_drive_folder_id(),
        MediaLineChange::DeleteNotDue(state) => log_delete_not_due(state),
    }
}

fn log_delete_reported() {
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(CallMedia::Purged),
        "the desktop reported that it deleted a call's local media files"
    );
}

fn log_bad_drive_folder_id() {
    tracing::warn!(
        error.kind = "call_media_bad_drive_folder_id",
        "a media_archived line names no Drive folder id, or one with characters a Drive id never holds; the line is stored and the record is unchanged"
    );
}

fn log_delete_not_due(state: CallMedia) {
    tracing::warn!(
        error.kind = "call_media_delete_not_due",
        lifecycle.name = "call_media",
        lifecycle.from = <&'static str>::from(state),
        "a media_purged line names a record the purge job has not marked; the record is unchanged"
    );
}

fn log_moved(state: CallMedia) {
    tracing::info!(
        lifecycle.name = "call_media",
        lifecycle.to = <&'static str>::from(state),
        "call media record moved"
    );
}

fn log_no_call() {
    tracing::warn!(
        error.kind = "call_media_without_call",
        "a media_finalized line has no call; the line is stored and the purge job's replay makes the record once the call exists"
    );
}

fn log_no_record() {
    tracing::warn!(
        error.kind = "call_media_without_record",
        "a media line names a call with no media record; the line is stored, and the purge job's replay applies an archive line later"
    );
}

fn log_refused(refusal: CallMediaError) {
    tracing::warn!(
        error.kind = "call_media_transition_refused",
        lifecycle.name = "call_media",
        lifecycle.from = <&'static str>::from(refusal.current),
        "the media record does not take the line's event; the record is unchanged"
    );
}
