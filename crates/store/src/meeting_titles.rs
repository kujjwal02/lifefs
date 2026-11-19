//! Titles a meeting gets after capture: a generated one for an untitled call, or the owner's.

use lifefs_core::MeetingId;

use crate::{Result, Store};

/// What a generated title did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedTitleOutcome {
    Stored,
    /// The meeting has a title already. Nothing changed.
    KeptExisting,
}

impl Store {
    /// Meetings with no title and a kept transcript, newest first, at most `limit`.
    ///
    /// # Errors
    /// [`crate::Error::Database`].
    pub async fn untitled_meetings(&self, limit: u32) -> Result<Vec<MeetingId>> {
        let _ = limit;
        todo!()
    }

    /// Stores a generated title on a meeting that has none, and indexes it for search.
    ///
    /// # Errors
    /// [`crate::Error::MeetingNotFound`], [`crate::Error::Database`].
    pub async fn store_generated_title(
        &self,
        meeting: MeetingId,
        title: &str,
    ) -> Result<GeneratedTitleOutcome> {
        let _ = (meeting, title);
        todo!()
    }
}
