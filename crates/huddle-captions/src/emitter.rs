//! Numbers a huddle's lines and hands them to the outbox, one at a time, in order. A declined
//! huddle's emitter drops every line, so nothing of it reaches the outbox.

use std::collections::{HashSet, VecDeque};

use lifefs_core::{CallAdmission, SourceKind};

use crate::line::HuddleLine;
use crate::outbox::{Enqueued, LineOutbox, OutboxRefused, PendingUpload, StoredHuddle};
use crate::state::{HuddleId, ReaderState, line_hash};

pub(crate) struct Emitter {
    state: ReaderState,
    /// Decided once, when the reader first saw the huddle.
    admission: CallAdmission,
    waiting: VecDeque<HuddleLine>,
    /// Set after a restart: the hashes of the lines Slack shows again that the outbox already
    /// holds. Kept until a batch with captions passes, since Slack rebuilds the window in steps.
    resume_sent: Option<HashSet<String>>,
}

impl Emitter {
    pub(crate) fn new(state: ReaderState, admission: CallAdmission) -> Self {
        Self {
            state,
            admission,
            waiting: VecDeque::new(),
            resume_sent: None,
        }
    }

    /// Continues the huddle the cursor `state` names, after what the outbox already holds of it.
    /// Slack still shows the lines read before the restart, and those the outbox holds are not
    /// sent again.
    pub(crate) fn resumed(mut state: ReaderState, stored: &StoredHuddle) -> Self {
        state.last_seq = stored.last_seq(&state);
        let sent = stored.sent_hashes();
        Self {
            state,
            admission: CallAdmission::Record,
            waiting: VecDeque::new(),
            resume_sent: (!sent.is_empty()).then_some(sent),
        }
    }

    pub(crate) fn huddle_id(&self) -> &HuddleId {
        &self.state.huddle_id
    }

    pub(crate) fn state(&self) -> &ReaderState {
        &self.state
    }

    pub(crate) const fn admission(&self) -> CallAdmission {
        self.admission
    }

    pub(crate) fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(crate) fn push(&mut self, lines: Vec<HuddleLine>) {
        match self.admission {
            CallAdmission::Record => {}
            CallAdmission::Decline => return,
        }
        let lines = match self.resume_sent.take() {
            Some(sent) => {
                let has_captions = lines.iter().any(|line| {
                    matches!(line, HuddleLine::Row { .. } | HuddleLine::Overlay { .. })
                });
                // The rows may come in a later batch, so keep looking until captions pass.
                let rest = lines
                    .into_iter()
                    .filter(|line| line_hash(line).is_none_or(|hash| !sent.contains(&hash)))
                    .collect();
                if !has_captions {
                    self.resume_sent = Some(sent);
                }
                rest
            }
            None => lines,
        };
        self.waiting.extend(lines);
    }

    /// Sends every waiting line. Stops at the first refusal and keeps that line for the next
    /// call. Returns whether the state moved. A line the app withholds is dropped before it
    /// gets a seq, so the numbers stay gapless.
    pub(crate) fn flush(&mut self, outbox: &impl LineOutbox) -> Result<bool, OutboxRefused> {
        let mut has_moved = false;
        while let Some(line) = self.waiting.pop_front() {
            let seq = self.state.last_seq + 1;
            let observed_at = line.seen_at();
            let upload = PendingUpload {
                source_kind: SourceKind::SlackHuddle,
                external_id: self.state.huddle_id.external_id(seq),
                stream_key: self.state.huddle_id.as_str().to_owned(),
                observed_at,
                body: line.clone(),
            };
            match outbox.enqueue(upload) {
                Ok(Enqueued::Stored) => {}
                Ok(Enqueued::Withheld) => continue,
                Err(refusal) => {
                    self.waiting.push_front(line);
                    return Err(refusal);
                }
            }
            self.state.last_seq = seq;
            self.state.last_seen_at = self.state.last_seen_at.max(observed_at);
            has_moved = true;
        }
        Ok(has_moved)
    }
}
