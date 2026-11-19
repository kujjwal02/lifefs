//! The port to the outbox. The desktop app implements `LineOutbox` over `lifefs-outbox` at merge.

use jiff::Timestamp;
use lifefs_core::SourceKind;

use crate::line::HuddleLine;

/// What `POST /observations` takes for one huddle line.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingUpload {
    pub source_kind: SourceKind,
    /// `<huddle id>:<seq>`.
    pub external_id: String,
    /// The huddle id, which groups the lines of one huddle.
    pub stream_key: String,
    pub observed_at: Timestamp,
    /// The line as a JSON object.
    pub body: serde_json::Value,
}

/// The outbox could not take a line. The reader keeps the line and tries again on the next poll.
#[derive(Debug, thiserror::Error)]
#[error("the outbox did not accept the line: {reason}")]
pub struct OutboxRefused {
    pub reason: String,
}

pub trait LineOutbox {
    /// Whether the app keeps `line` on this Mac now, such as a content line while the source is
    /// paused (decision 54). The reader asks before it gives the line a seq, so a held line
    /// leaves no gap in the huddle's numbers.
    fn is_withheld(&self, line: &HuddleLine) -> bool;

    /// Commits the line before it returns, so the reader advances its seq only after `Ok`.
    ///
    /// # Errors
    ///
    /// Returns `OutboxRefused` when the line is not stored.
    fn enqueue(&self, upload: PendingUpload) -> Result<(), OutboxRefused>;
}
