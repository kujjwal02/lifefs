//! Numbers a huddle's lines and hands them to the outbox, one at a time, in order.

use std::collections::VecDeque;

use lifefs_core::SourceKind;

use crate::line::HuddleLine;
use crate::outbox::{LineOutbox, OutboxRefused, PendingUpload};
use crate::state::{HuddleId, ReaderState, line_hash};

pub(crate) struct Emitter {
    state: ReaderState,
    waiting: VecDeque<HuddleLine>,
    /// A `titled` line the app held back after the tracker counted it as sent, because a pause
    /// began in between. It goes out first once the app stops withholding it, so the huddle
    /// keeps its real title.
    held_title: Option<HuddleLine>,
    /// Set after a restart: lines up to the one with this hash went out in the earlier run.
    resume_after_hash: Option<String>,
}

impl Emitter {
    pub(crate) fn new(state: ReaderState) -> Self {
        Self {
            state,
            waiting: VecDeque::new(),
            held_title: None,
            resume_after_hash: None,
        }
    }

    /// Continues the huddle in `state`. Slack still shows the lines read before the restart, and
    /// the first batches of them are not sent again.
    pub(crate) fn resumed(state: ReaderState) -> Self {
        let resume_after_hash =
            (!state.last_line_hash.is_empty()).then(|| state.last_line_hash.clone());
        Self {
            state,
            waiting: VecDeque::new(),
            held_title: None,
            resume_after_hash,
        }
    }

    pub(crate) fn huddle_id(&self) -> &HuddleId {
        &self.state.huddle_id
    }

    pub(crate) fn state(&self) -> &ReaderState {
        &self.state
    }

    pub(crate) fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(crate) fn push(&mut self, lines: Vec<HuddleLine>) {
        let lines = match self.resume_after_hash.take() {
            Some(hash) => match drop_through_hash(lines, &hash) {
                ResumeOutcome::Matched(rest) => rest,
                ResumeOutcome::Unmatched {
                    lines,
                    has_captions,
                } => {
                    // The rows may come in a later batch, so keep looking until captions pass.
                    if !has_captions {
                        self.resume_after_hash = Some(hash);
                    }
                    lines
                }
            },
            None => lines,
        };
        self.waiting.extend(lines);
    }

    /// Sends every waiting line. Stops at the first refusal and keeps that line for the next
    /// call. Returns whether the state moved. A line the app withholds is dropped before it
    /// gets a seq, so the numbers stay gapless.
    pub(crate) fn flush(&mut self, outbox: &impl LineOutbox) -> Result<bool, OutboxRefused> {
        let mut has_moved = false;
        if self
            .held_title
            .as_ref()
            .is_some_and(|title| !outbox.is_withheld(title))
            && let Some(title) = self.held_title.take()
        {
            self.waiting.push_front(title);
        }
        while let Some(line) = self.waiting.front() {
            if outbox.is_withheld(line) {
                if let Some(dropped) = self.waiting.pop_front()
                    && matches!(dropped, HuddleLine::Titled { .. })
                {
                    self.held_title = Some(dropped);
                }
                continue;
            }
            let seq = self.state.last_seq + 1;
            let observed_at = line.seen_at();
            let body = serde_json::to_value(line).map_err(|error| OutboxRefused {
                reason: format!("the line is not JSON: {error}"),
            })?;
            outbox.enqueue(PendingUpload {
                source_kind: SourceKind::SlackHuddle,
                external_id: self.state.huddle_id.external_id(seq),
                stream_key: self.state.huddle_id.as_str().to_owned(),
                observed_at,
                body,
            })?;
            self.state.last_seq = seq;
            // Slack never shows a heartbeat again, so a resume could not find its hash.
            if !matches!(line, HuddleLine::Heartbeat { .. }) {
                self.state.last_line_hash = line_hash(line);
            }
            self.state.last_seen_at = self.state.last_seen_at.max(observed_at);
            self.waiting.pop_front();
            has_moved = true;
        }
        Ok(has_moved)
    }
}

enum ResumeOutcome {
    Matched(Vec<HuddleLine>),
    Unmatched {
        lines: Vec<HuddleLine>,
        has_captions: bool,
    },
}

/// Drops the lines through the last one that hashes to `hash`.
fn drop_through_hash(lines: Vec<HuddleLine>, hash: &str) -> ResumeOutcome {
    if let Some(index) = lines.iter().rposition(|line| line_hash(line) == hash) {
        return ResumeOutcome::Matched(lines.into_iter().skip(index + 1).collect());
    }
    let has_captions = lines
        .iter()
        .any(|line| matches!(line, HuddleLine::Row { .. } | HuddleLine::Overlay { .. }));
    ResumeOutcome::Unmatched {
        lines,
        has_captions,
    }
}
