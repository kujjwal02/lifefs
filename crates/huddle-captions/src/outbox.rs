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
    pub body: HuddleLine,
}

/// The outbox could not take a line. The reader keeps the line and tries again on the next poll.
#[derive(Debug, thiserror::Error)]
#[error("the outbox did not accept the line: {reason}")]
pub struct OutboxRefused {
    pub reason: String,
}

/// What the outbox did with a line it did not refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    Stored,
    /// The app keeps the line on this Mac now, such as a content line while the source is paused
    /// (decision 54). It is an expected outcome, not a failure, and the line gets no seq.
    Withheld,
}

pub trait LineOutbox {
    /// Commits the line before it returns, so the reader advances its seq only after `Stored`.
    /// The app reads its pause switch once, here, so one line gets one decision and a withheld
    /// line leaves no gap in the huddle's numbers.
    ///
    /// # Errors
    ///
    /// Returns `OutboxRefused` when the line is not stored and was not withheld.
    fn enqueue(&self, upload: PendingUpload) -> Result<Enqueued, OutboxRefused>;
}
