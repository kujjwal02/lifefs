//! The outbox as the drainer sees it. The types and methods match `lifefs_outbox` (the host
//! agent's crate, per the phase 2 contract), so the merge replaces this file with
//! `impl OutboxPort for lifefs_outbox::Outbox` and deletes `NoOutboxYet`.

use jiff::Timestamp;
use lifefs_core::SourceKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutboxId(pub i64);

/// What `PUT /observations/{source}/{external_id}` takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpload {
    pub source: SourceKind,
    /// `<session_id>:<seq>` for Meet (decision 8).
    pub external_id: String,
    pub stream_key: String,
    pub observed_at: Timestamp,
    /// A JSON object, kept byte for byte: the server hashes the exact bytes.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedUpload {
    pub id: OutboxId,
    pub upload: PendingUpload,
    pub attempt: u32,
}

/// Why the server refused an upload for good. A closed code, never row content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectReason(pub String);

#[derive(Debug, thiserror::Error)]
#[error("outbox: {0}")]
pub struct OutboxPortError(pub String);

pub trait OutboxPort: Send + Sync + 'static {
    /// Moves up to `max` `Pending` rows to `Sending`, oldest first.
    ///
    /// # Errors
    ///
    /// When the outbox file cannot be read.
    fn claim_batch(&self, max: usize) -> Result<Vec<ClaimedUpload>, OutboxPortError>;
    /// # Errors
    ///
    /// When the outbox file cannot be written.
    fn mark_sent(&self, ids: &[OutboxId]) -> Result<(), OutboxPortError>;
    /// # Errors
    ///
    /// When the outbox file cannot be written.
    fn mark_rejected(&self, id: OutboxId, reason: RejectReason) -> Result<(), OutboxPortError>;
    /// Returns `Sending` rows to `Pending` after a transport failure.
    ///
    /// # Errors
    ///
    /// When the outbox file cannot be written.
    fn release(&self, ids: &[OutboxId]) -> Result<(), OutboxPortError>;

    /// Returns rows a crash left in `Sending` to `Pending`. Called once, before the first claim.
    ///
    /// # Errors
    ///
    /// When the outbox file cannot be written.
    fn requeue_interrupted(&self) -> Result<usize, OutboxPortError>;
}

/// Stands in until `lifefs_outbox` is merged: it never has a row, so the drainer runs and idles.
pub struct NoOutboxYet;

impl OutboxPort for NoOutboxYet {
    fn claim_batch(&self, _max: usize) -> Result<Vec<ClaimedUpload>, OutboxPortError> {
        Ok(Vec::new())
    }

    fn mark_sent(&self, _ids: &[OutboxId]) -> Result<(), OutboxPortError> {
        Ok(())
    }

    fn mark_rejected(&self, _id: OutboxId, _reason: RejectReason) -> Result<(), OutboxPortError> {
        Ok(())
    }

    fn requeue_interrupted(&self) -> Result<usize, OutboxPortError> {
        Ok(0)
    }

    fn release(&self, _ids: &[OutboxId]) -> Result<(), OutboxPortError> {
        Ok(())
    }
}
