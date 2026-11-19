//! The huddle reader's lines go into the same outbox as the Meet host's events, and the drainer
//! uploads both.

use std::sync::Arc;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::line::HuddleLine;
use lifefs_huddle_captions::{LineOutbox, OutboxRefused, PendingUpload};
use lifefs_outbox::Outbox;

use crate::source_switches::SourceSwitches;

/// The reader's own gate holds content back while the huddle is stopped or paused. This adapter
/// is the second gate (decision 54): the emitter asks it before it numbers a line, so a race
/// with the pause switch or a reader bug cannot upload a name and a dropped line leaves no gap.
pub struct OutboxLines {
    pub outbox: Arc<Outbox>,
    pub switches: Arc<SourceSwitches>,
}

impl LineOutbox for OutboxLines {
    fn is_withheld(&self, line: &HuddleLine) -> bool {
        line.is_content() && self.switches.is_paused(SourceKind::SlackHuddle)
    }

    fn enqueue(&self, upload: PendingUpload) -> Result<(), OutboxRefused> {
        let PendingUpload {
            source_kind,
            external_id,
            stream_key,
            observed_at,
            body,
        } = upload;
        if self.is_withheld_body(&body) {
            // The pause began after the emitter's check. A refusal keeps the line unnumbered; the
            // emitter's next check drops it.
            return Err(OutboxRefused {
                reason: "the source was paused".to_owned(),
            });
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

impl OutboxLines {
    /// A body that is not a huddle line counts as content: the reader only writes lines, so it is
    /// a bug to hold back.
    fn is_withheld_body(&self, body: &serde_json::Value) -> bool {
        serde_json::from_value::<HuddleLine>(body.clone())
            .map_or(self.switches.is_paused(SourceKind::SlackHuddle), |line| {
                self.is_withheld(&line)
            })
    }
}
