//! The huddle reader's lines go into the same outbox as the Meet host's events, and the drainer
//! uploads both.

use std::sync::Arc;

use lifefs_core::SourceKind;
use lifefs_huddle_captions::line::HuddleLine;
use lifefs_huddle_captions::{
    Enqueued, HuddleId, LineOutbox, OutboxRefused, OutboxUnreadable, PendingUpload, StoredHuddle,
};
use lifefs_outbox::Outbox;
use tokio::sync::watch;

use super::cursor::HuddleCursor;

/// The reader's own gate holds content back while the huddle is stopped, and drops every line of
/// a declined huddle. This adapter is the second gate for both: it withholds every line of a huddle
/// the cursor holds declined, and asks whether the menu stopped the huddle when a content line was
/// seen. So a race with the Stop or a reader bug cannot upload a name, a line read late is judged
/// by when Slack showed it, and a withheld line leaves no gap.
pub struct OutboxLines {
    pub outbox: Arc<Outbox>,
    /// Holds the menu's Stop and when it came.
    pub cursor: watch::Receiver<HuddleCursor>,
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
        let is_withheld = {
            let cursor = self.cursor.borrow();
            cursor.is_declined(&stream_key)
                || (body.is_content() && cursor.is_stopped_at(&stream_key, observed_at))
        };
        if is_withheld {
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

    /// Every row of the huddle's stream, sent or not. A seq counts even when its body does not
    /// read back as a line, so a resume never reuses it.
    fn stored_lines(&self, huddle_id: &HuddleId) -> Result<StoredHuddle, OutboxUnreadable> {
        let rows = self
            .outbox
            .stream_rows(SourceKind::SlackHuddle, huddle_id.as_str())
            .map_err(|error| OutboxUnreadable {
                reason: error.to_string(),
            })?;
        let mut stored = StoredHuddle::default();
        for row in rows {
            if let Some(seq) = huddle_id.seq_of(&row.external_id) {
                stored.highest_seq = stored.highest_seq.max(seq);
            }
            if let Ok(line) = serde_json::from_str::<HuddleLine>(&row.body) {
                stored.lines.push(line);
            }
        }
        Ok(stored)
    }
}
