//! The media module's side of the meeting purge (decision 93): the purge asks for the erase on
//! each sweep, the record moves to `EraseDue`, and the purge-due poll hands it to the desktop.

use crate::call_port::{CallId, CallStoreError};
use crate::meeting_purge::{DeletedMeetingMedia, MediaErasure};
use crate::postgres_store::PostgresStore;

use super::MediaErase;

#[async_trait::async_trait]
impl DeletedMeetingMedia for PostgresStore {
    async fn erase_deleted_meeting_media(
        &self,
        call: CallId,
    ) -> Result<MediaErasure, CallStoreError> {
        Ok(match self.0.request_media_erase(call).await? {
            MediaErase::NoRecord => MediaErasure::NoMedia,
            MediaErase::Pending => MediaErasure::Pending,
            MediaErase::Erased => MediaErasure::Erased,
        })
    }
}
