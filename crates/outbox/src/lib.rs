//! The desktop app's outbox. Every observation is committed here before its producer is told it
//! is safe (decision 8), then a drainer uploads it. The native messaging host and the drainer
//! are different processes and open the same file, so every write takes the database lock up
//! front.

mod click_requests;
mod entry;
mod error;
mod extension_hellos;
mod reader_states;
mod resume_requests;
mod retention;
mod retry;
mod row_state;
mod schema;
mod source_pauses;
mod stop_requests;
mod store;
mod stream_rows;
mod tail;
mod unsent_rows;
mod write_mark;

pub use click_requests::{ClickPresses, ClickRequest};
pub use entry::{InvalidTransition, OutboxEntry, OutboxEvent, RowFault};
pub use error::OutboxError;
pub use extension_hellos::ExtensionHello;
pub use resume_requests::ResumeRequest;
pub use retry::{RefusedRows, StuckSession};
pub use source_pauses::{JUDGED_STARTS_SPAN, PauseChange, is_judgeable};
pub use stop_requests::StopRequest;
pub use store::{ClaimedUpload, Outbox, PendingUpload};
pub use stream_rows::{MarkKinds, StoredRow};
pub use tail::{TailFrom, TailRow};
pub use write_mark::WriteMark;

/// A row's id. Rows keep their order: a lower id was enqueued first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutboxId(i64);

impl OutboxId {
    #[must_use]
    pub const fn from_row(raw: i64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn as_row(self) -> i64 {
        self.0
    }
}

impl std::fmt::Display for OutboxId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}
