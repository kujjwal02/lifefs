//! The huddle reader's lines go into the same outbox as the Meet host's events, and the drainer
//! uploads both.

use std::sync::Arc;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::line::HuddleLine;
use lifefs_huddle_captions::{LineOutbox, OutboxRefused, PendingUpload};
use lifefs_outbox::Outbox;

use crate::source_switches::SourceSwitches;

/// The reader's own gate holds content back while the huddle is stopped or paused. This adapter
/// is the second gate (decision 54): a content line that reaches it while `slack-huddle` is paused
/// is dropped, so a race with the pause switch or a reader bug cannot upload a name.
pub struct OutboxLines {
    pub outbox: Arc<Outbox>,
    pub switches: Arc<SourceSwitches>,
}

impl OutboxLines {
    /// Whether the line is content that must not leave the Mac now. A body that is not a huddle
    /// line is treated as content: the reader only writes lines, so it is a bug to hold back.
    fn is_withheld(&self, body: &serde_json::Value) -> bool {
        if !self.switches.is_paused(SourceKind::SlackHuddle) {
            return false;
        }
        serde_json::from_value::<HuddleLine>(body.clone()).map_or(true, |line| line.is_content())
    }
}

impl LineOutbox for OutboxLines {
    fn enqueue(&self, upload: PendingUpload) -> Result<(), OutboxRefused> {
        let PendingUpload {
            source_kind,
            external_id,
            stream_key,
            observed_at,
            body,
        } = upload;
        if self.is_withheld(&body) {
            // Accepted and dropped, not refused: a refusal makes the reader retry the line, and
            // it would upload at the Resume.
            tracing::debug!("dropped a huddle content line while the source is paused");
            return Ok(());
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
            .map(|_| ())
            .map_err(|error| OutboxRefused {
                reason: error.to_string(),
            })
    }
}
