//! The port to the outbox. The desktop app implements `LineOutbox` over `lifefs-outbox` at merge.

use std::collections::HashSet;

use jiff::Timestamp;
use lifefs_core::SourceKind;

use crate::line::HuddleLine;
use crate::state::{HuddleId, ReaderState, line_hash};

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

/// What the outbox already holds of one huddle. The outbox is the record of what the reader
/// handed over; the cursor on the server is stored a few seconds behind it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredHuddle {
    /// The highest seq stored, 0 when none.
    pub highest_seq: u64,
    /// The stored lines that read back, oldest first.
    pub lines: Vec<HuddleLine>,
}

impl StoredHuddle {
    /// The seq a resumed huddle continues after. The cursor counts only when the outbox holds
    /// fewer lines than it names, such as after the outbox file was replaced.
    #[must_use]
    pub fn last_seq(&self, cursor: &ReaderState) -> u64 {
        self.highest_seq.max(cursor.last_seq)
    }

    /// The hashes of the stored lines Slack shows again, so a resumed run does not send them twice.
    #[must_use]
    pub fn sent_hashes(&self) -> HashSet<String> {
        self.lines.iter().filter_map(line_hash).collect()
    }
}

/// The outbox could not be read.
#[derive(Debug, thiserror::Error)]
#[error("the outbox could not be read: {reason}")]
pub struct OutboxUnreadable {
    pub reason: String,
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

    /// What the outbox holds of `huddle_id`, read when a huddle resumes.
    ///
    /// # Errors
    ///
    /// Returns `OutboxUnreadable` when the outbox cannot be read.
    fn stored_lines(&self, huddle_id: &HuddleId) -> Result<StoredHuddle, OutboxUnreadable>;
}
