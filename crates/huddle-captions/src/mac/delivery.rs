//! Hands a huddle's lines to the outbox, and ends or resumes huddles.

use jiff::Timestamp;

use super::huddle::Huddle;
use super::watcher::Watcher;
use crate::Notice;
use crate::emitter::Emitter;
use crate::line::HuddleLine;
use crate::outbox::LineOutbox;

impl<O: LineOutbox, N: FnMut(Notice)> Watcher<O, N> {
    /// The earlier run's huddle, when this window is its channel. A window for another channel
    /// means the earlier huddle is over.
    pub(super) fn take_resume(&mut self, channel: &str) -> Option<Emitter> {
        let pending = self.resume.take()?;
        if pending.state.channel == channel {
            return Some(Emitter::resumed(pending.state));
        }
        self.resume = Some(pending);
        self.discard_resume();
        None
    }

    /// The earlier run's huddle never showed again. Sends its `ended` line.
    pub(super) fn discard_resume(&mut self) {
        let Some(pending) = self.resume.take() else {
            return;
        };
        let ended_at = pending.state.last_seen_at;
        let channel = pending.state.channel.clone();
        let mut emitter = Emitter::new(pending.state);
        emitter.push(vec![HuddleLine::Ended { seen_at: ended_at }]);
        self.finish_emitter(emitter, channel);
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

    pub(super) fn end_huddle(&mut self) {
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
            channel,
            ..
        } = huddle;
        emitter.push(tracker.end(ended_at));
        self.finish_emitter(emitter, channel);
    }

    /// Sends an ended huddle's last lines, keeps them for retry when the outbox refuses, and
    /// tells the app the huddle is over.
    fn finish_emitter(&mut self, mut emitter: Emitter, channel: String) {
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
        (self.notify)(Notice::HuddleEnded { huddle_id, channel });
    }
}
