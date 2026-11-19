//! The huddle reader's lines go into the same outbox as the Meet host's events, and the drainer
//! uploads both.

use std::sync::Arc;

use lifefs_huddle_captions::{LineOutbox, OutboxRefused, PendingUpload};
use lifefs_outbox::Outbox;

pub struct OutboxLines(pub Arc<Outbox>);

impl LineOutbox for OutboxLines {
    fn enqueue(&self, upload: PendingUpload) -> Result<(), OutboxRefused> {
        let PendingUpload {
            source_kind,
            external_id,
            stream_key,
            observed_at,
            body,
        } = upload;
        // The outbox keeps the bytes as given and every retry sends them unchanged.
        let body = serde_json::to_string(&body).map_err(|error| OutboxRefused {
            reason: format!("the line is not JSON: {error}"),
        })?;
        self.0
            .enqueue(lifefs_outbox::PendingUpload {
                source: source_kind,
                external_id,
                stream_key,
                observed_at,
                body,
            })
            .map(|_| ())
            .map_err(|error| OutboxRefused {
                reason: error.to_string(),
            })
    }
}
