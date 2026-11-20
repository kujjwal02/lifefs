//! Hands a huddle's lines to the outbox, and ends or resumes huddles.

use jiff::Timestamp;
use lifefs_core::CallAdmission;

use super::huddle::Huddle;
use super::watcher::Watcher;
use crate::emitter::Emitter;
use crate::line::{HuddleEndCause, HuddleLine};
use crate::outbox::{LineOutbox, StoredHuddle};
use crate::{Notice, Resume};

impl<O: LineOutbox, N: FnMut(Notice)> Watcher<O, N> {
    /// The earlier run's huddle, when this window is its channel. A window for another channel
    /// means the earlier huddle is over.
    pub(super) fn take_resume(&mut self, channel: &str) -> Option<Emitter> {
        let pending = self.resume.take()?;
        if pending.reader.channel_key == self.channel_keys.key_of(channel) {
            return Some(self.continue_huddle(pending));
        }
        self.resume = Some(pending);
        self.discard_resume();
        None
    }

    /// An emitter for the huddle the cursor `state` names, numbering after the outbox's highest
    /// seq. An unreadable outbox leaves the cursor's seq: the enqueue that follows fails the same
    /// way, and the reader keeps its lines until the outbox reads again. A declined huddle stays
    /// declined and reads nothing.
    fn continue_huddle(&self, pending: Resume) -> Emitter {
        let Resume {
            reader: state,
            admission,
        } = pending;
        match admission {
            CallAdmission::Record => {}
            CallAdmission::Decline => return Emitter::new(state, admission),
        }
        let stored = self
            .outbox
            .stored_lines(&state.huddle_id)
            .unwrap_or_else(|error| {
                tracing::warn!(exception.message = %error, "could not read the huddle's stored lines");
                StoredHuddle::default()
            });
        Emitter::resumed(state, &stored)
    }

    /// The waiting huddle did not show again in a window list Slack gave. Sends its `ended`
    /// line as a loss, at the time the reader last saw it.
    pub(super) fn discard_resume(&mut self) {
        let Some(pending) = self.resume.take() else {
            return;
        };
        let ended_at = pending.reader.last_seen_at;
        let mut emitter = self.continue_huddle(pending);
        emitter.push(vec![HuddleLine::Ended {
            seen_at: ended_at,
            cause: HuddleEndCause::Lost,
        }]);
        self.finish_emitter(emitter);
    }

    /// The reader lost sight of the huddle without the person leaving it: Slack is gone or the
    /// permission is. The huddle waits to resume like one from an earlier run, so its window
    /// coming back keeps its id and its call. Lines the outbox has not taken cannot wait in a
    /// cursor, so such a huddle ends as a loss instead, which the server may still rejoin.
    pub(super) fn lose_huddle(&mut self) {
        let Some(huddle) = &mut self.huddle else {
            return;
        };
        huddle.emitter.push(huddle.tracker.take_lines());
        Self::flush(
            &mut huddle.emitter,
            &self.outbox,
            &mut self.notify,
            &mut self.has_reported_refusal,
        );
        if huddle.emitter.has_waiting() {
            self.end_huddle(HuddleEndCause::Lost);
            return;
        }
        let state = huddle.emitter.state().clone();
        let admission = huddle.emitter.admission();
        self.huddle = None;
        // One huddle waits at a time; an older waiting one is over.
        self.discard_resume();
        self.resume = Some(Resume {
            reader: state,
            admission,
        });
    }

    pub(super) fn send_lines(&mut self) {
        let Some(huddle) = &mut self.huddle else {
            return;
        };
        huddle.emitter.push(huddle.tracker.take_lines());
        Self::flush(
            &mut huddle.emitter,
            &self.outbox,
            &mut self.notify,
            &mut self.has_reported_refusal,
        );
    }

    /// Sends what the outbox accepts, and tells the app the new state after each batch.
    fn flush(emitter: &mut Emitter, outbox: &O, notify: &mut N, has_reported_refusal: &mut bool) {
        match emitter.flush(outbox) {
            Ok(true) => {
                *has_reported_refusal = false;
                notify(Notice::StateAdvanced(emitter.state().clone()));
            }
            Ok(false) => {}
            Err(refusal) => {
                tracing::warn!(exception.message = %refusal, "the outbox refused a huddle line");
                if !std::mem::replace(has_reported_refusal, true) {
                    notify(Notice::OutboxRefused {
                        reason: refusal.reason,
                    });
                }
            }
        }
    }

    pub(super) fn drain_ended(&mut self) {
        for emitter in &mut self.draining {
            Self::flush(
                emitter,
                &self.outbox,
                &mut self.notify,
                &mut self.has_reported_refusal,
            );
        }
        self.draining.retain(Emitter::has_waiting);
    }

    pub(super) fn end_huddle(&mut self, cause: HuddleEndCause) {
        let Some(huddle) = self.huddle.take() else {
            return;
        };
        let ended_at = if huddle.phase.has_lost_window() {
            huddle.last_seen_at
        } else {
            Timestamp::now()
        };
        let Huddle {
            tracker,
            mut emitter,
            ..
        } = huddle;
        emitter.push(tracker.end(ended_at, cause));
        self.finish_emitter(emitter);
    }

    /// Sends an ended huddle's last lines, keeps them for retry when the outbox refuses, and
    /// tells the app the huddle is over.
    fn finish_emitter(&mut self, mut emitter: Emitter) {
        Self::flush(
            &mut emitter,
            &self.outbox,
            &mut self.notify,
            &mut self.has_reported_refusal,
        );
        let huddle_id = emitter.huddle_id().clone();
        if emitter.has_waiting() {
            self.draining.push(emitter);
        }
        (self.notify)(Notice::HuddleEnded { huddle_id });
    }
}
