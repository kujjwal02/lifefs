//! The huddle reader's lines go into the same outbox as the Meet host's events, and the drainer
//! uploads both.

use std::sync::Arc;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::{Enqueued, LineOutbox, OutboxRefused, PendingUpload};
use lifefs_outbox::Outbox;

use crate::source_switches::SourceSwitches;

/// The reader's own gate holds content back while the huddle is stopped or paused. This adapter
/// is the second gate (decision 54): it asks whether the huddle was paused when the line was
/// seen, so a race with the pause switch or a reader bug cannot upload a name, a line read late
/// is judged by when Slack showed it, and a withheld line leaves no gap.
pub struct OutboxLines {
    pub outbox: Arc<Outbox>,
    pub switches: Arc<SourceSwitches>,
}

impl LineOutbox for OutboxLines {
    fn enqueue(&self, upload: PendingUpload) -> Result<Enqueued, OutboxRefused> {
        let PendingUpload {
            source_kind,
            external_id,
            stream_key,
            observed_at,
            body,
        } = upload;
        if body.is_content()
            && self
                .switches
                .was_paused_at(SourceKind::SlackHuddle, observed_at)
        {
            return Ok(Enqueued::Withheld);
        }
        // The outbox keeps the bytes as given and every retry sends them unchanged.
        let body = serde_json::to_string(&body).map_err(|error| OutboxRefused {
            reason: format!("the line is not JSON: {error}"),
        })?;
        self.outbox
            .enqueue(lifefs_outbox::PendingUpload {
                source: source_kind,
                external_id,
                stream_key,
                observed_at,
                body,
            })
            .map(|_| Enqueued::Stored)
            .map_err(|error| OutboxRefused {
                reason: error.to_string(),
            })
    }
}
