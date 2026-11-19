//! Numbers a huddle's lines and hands them to the outbox, one at a time, in order.

use std::collections::VecDeque;

use lifefs_core::SourceKind;

use crate::line::HuddleLine;
use crate::outbox::{Enqueued, LineOutbox, OutboxRefused, PendingUpload};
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
    /// gets a seq, so the numbers stay gapless. A `started` line that still has its names is
    /// sent without them, and its names wait as a `titled` line.
    pub(crate) fn flush(&mut self, outbox: &impl LineOutbox) -> Result<bool, OutboxRefused> {
        let mut has_moved = false;
        if let Some(title) = self.held_title.take() {
            self.waiting.push_front(title);
        }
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
                Ok(Enqueued::Withheld) => {
                    self.keep_names(line);
                    continue;
                }
                Err(refusal) => {
                    self.waiting.push_front(line);
                    return Err(refusal);
                }
            }
            self.state.last_seq = seq;
            // Only a line Slack shows again can mark where a resumed run picks up.
            if is_shown_again(&line) {
                self.state.last_line_hash = line_hash(&line);
            }
            self.state.last_seen_at = self.state.last_seen_at.max(observed_at);
            has_moved = true;
        }
        Ok(has_moved)
    }

    /// The huddle ended. A title still held means the pause lasted to the end, and decision 54
    /// drops it, so a retry from `draining` after the pause lifts never sends it.
    pub(crate) fn forget_held_title(&mut self) {
        self.held_title = None;
    }

    /// The app withheld `line`. A title is held for the resume. A `started` line goes again
    /// without its names, and its names are held.
    fn keep_names(&mut self, line: HuddleLine) {
        match line {
            HuddleLine::Titled { .. } => self.held_title = Some(line),
            HuddleLine::Started { .. } => {
                let (bare, titled) = line.split_names();
                self.held_title = titled;
                self.waiting.push_front(bare);
            }
            HuddleLine::Row { .. }
            | HuddleLine::Overlay { .. }
            | HuddleLine::Tile { .. }
            | HuddleLine::TileGone { .. }
            | HuddleLine::Health { .. }
            | HuddleLine::Language { .. }
            | HuddleLine::LayoutProfile { .. }
            | HuddleLine::CaptionsTabPressed { .. }
            | HuddleLine::RecordingStopped { .. }
            | HuddleLine::RecordingResumed { .. }
            | HuddleLine::Heartbeat { .. }
            | HuddleLine::Ended { .. } => {}
        }
    }
}

enum ResumeOutcome {
    Matched(Vec<HuddleLine>),
    Unmatched {
        lines: Vec<HuddleLine>,
        has_captions: bool,
    },
}

/// Drops the lines Slack shows again through the last one that hashes to `hash`. The lines this
/// run made itself (its `titled`, health, presses) were never sent and keep their order: a
/// `health` line can hash the same as one from the earlier run, so matching it would drop the
/// run's own `titled` before it.
fn drop_through_hash(lines: Vec<HuddleLine>, hash: &str) -> ResumeOutcome {
    let matched = lines
        .iter()
        .rposition(|line| is_shown_again(line) && line_hash(line) == hash);
    if let Some(index) = matched {
        let rest = lines
            .into_iter()
            .enumerate()
            .filter(|(position, line)| *position > index || !is_shown_again(line))
            .map(|(_, line)| line)
            .collect();
        return ResumeOutcome::Matched(rest);
    }
    let has_captions = lines
        .iter()
        .any(|line| matches!(line, HuddleLine::Row { .. } | HuddleLine::Overlay { .. }));
    ResumeOutcome::Unmatched {
        lines,
        has_captions,
    }
}

/// Whether Slack shows this line again after a restart, so a resumed run reads it a second time.
/// Every other line is made by the run that sends it.
fn is_shown_again(line: &HuddleLine) -> bool {
    match line {
        HuddleLine::Row { .. }
        | HuddleLine::Overlay { .. }
        | HuddleLine::Tile { .. }
        | HuddleLine::TileGone { .. } => true,
        HuddleLine::Started { .. }
        | HuddleLine::Titled { .. }
        | HuddleLine::Health { .. }
        | HuddleLine::Language { .. }
        | HuddleLine::LayoutProfile { .. }
        | HuddleLine::CaptionsTabPressed { .. }
        | HuddleLine::RecordingStopped { .. }
        | HuddleLine::RecordingResumed { .. }
        | HuddleLine::Heartbeat { .. }
        | HuddleLine::Ended { .. } => false,
    }
}
