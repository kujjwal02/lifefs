//! Call media on the server: one record per call, its manifest, and the purge mark.
//!
//! The media files stay on the Mac. The server holds the record
//! (`lifefs_store::call_media`), which moves only through `lifefs_core::call_media::step`:
//! the desktop's `media_finalized`, `media_archived` and `media_purged` lines move it at
//! intake, and [`purge_job`] marks a record due for purge. The server never deletes a file;
//! the desktop deletes only what `GET /media/purge-due` lists.

pub mod purge_job;
pub(crate) mod routes;

pub use lifefs_store::call_media::{CallMediaRecord, LocalFiles, MediaLineChange, PurgeSweep};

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
}

/// Logs what a stored call-audio line did to its call's media record. No field holds a file
/// name or a call key.
pub fn log_line_change(change: MediaLineChange) {
    // One tracing call per function: each macro expansion counts toward the cognitive
    // complexity lint.
    match change {
        MediaLineChange::NotDue => {}
        MediaLineChange::Moved(state) => log_moved(state),
        MediaLineChange::NoCall => log_no_call(),
        MediaLineChange::NoRecord => log_no_record(),
        MediaLineChange::Refused(refusal) => log_refused(refusal),
    }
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
        "a media_finalized line has no call; the line is stored and no record is made"
    );
}

fn log_no_record() {
    tracing::warn!(
        error.kind = "call_media_without_record",
        "a media line names a call with no media record; the line is stored"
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
