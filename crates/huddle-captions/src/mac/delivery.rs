//! Hands a huddle's lines to the outbox, and ends or resumes huddles.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAdmission, CallLimits};

use super::huddle::Huddle;
use super::waiting::WaitingHuddle;
use super::watcher::Watcher;
use crate::emitter::Emitter;
use crate::line::{HuddleEndCause, HuddleLine};
use crate::outbox::{LineOutbox, StoredHuddle};
use crate::{Notice, Resume};

/// How long after the reader last saw a huddle a window in the same channel still continues it:
/// the server's rejoin window under its default idle limit, 10 min. Past it the server would
/// not join the lines to the old call either, so the window is a new huddle there too, and it is
/// judged against the pause like one. It is ten heartbeats, so a silent huddle that is still open,
/// whose seen time moves with each heartbeat, stays well inside it across an app restart.
const RESUME_GAP_LIMIT: SignedDuration =
    SignedDuration::from_millis(CallLimits::DEFAULT_REJOIN_WINDOW_MS as i64);

impl<O: LineOutbox, N: FnMut(Notice)> Watcher<O, N> {
    /// The waiting huddle, when this window is its channel and the gap since the reader last saw
    /// it is under `RESUME_GAP_LIMIT`. Any other window means the waiting huddle is over. A
    /// declined huddle continues at any gap: it sends no line, so its seen time does not move,
    /// and a pause decision only ever turns toward not recording.
    pub(super) fn take_resume(&mut self, channel: &str) -> Option<Emitter> {
        let pending = self.resume.take()?;
        let is_same_channel = pending.reader().channel_key == self.channel_keys.key_of(channel);
        let is_within_gap = match pending.admission() {
            CallAdmission::Record => {
                Timestamp::now().duration_since(pending.reader().last_seen_at) <= RESUME_GAP_LIMIT
            }
            CallAdmission::Decline => true,
        };
        if is_same_channel && is_within_gap {
            return Some(self.continue_huddle(pending));
        }
        if is_same_channel {
            tracing::info!("a huddle window showed past the resume gap; it is a new huddle");
        }
        self.resume = Some(pending);
        self.discard_resume();
        None
    }

    /// An emitter for the waiting huddle. A held one keeps its emitter and its waiting lines. A
    /// stored cursor numbers after the outbox's highest seq. An unreadable outbox leaves the
    /// cursor's seq: the enqueue that follows fails the same way, and the reader keeps its lines
    /// until the outbox reads again. A declined huddle stays declined and reads nothing.
    fn continue_huddle(&self, pending: WaitingHuddle) -> Emitter {
        let Resume {
            reader: state,
            admission,
        } = match pending {
            WaitingHuddle::Held(emitter) => return emitter,
            WaitingHuddle::Stored(resume) => resume,
        };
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
        let ended_at = pending.reader().last_seen_at;
        let mut emitter = self.continue_huddle(pending);
        emitter.push(vec![HuddleLine::Ended {
            seen_at: ended_at,
            cause: HuddleEndCause::Lost,
        }]);
        self.finish_emitter(emitter);
    }

    /// The reader lost sight of the huddle without the person leaving it: Slack is gone or the
    /// permission is. The huddle waits to resume like one from an earlier run, so its window
    /// coming back keeps its id, its call and its pause decision. Lines the outbox has not taken
    /// wait in the held emitter, which a restart loses.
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
        let Some(Huddle { emitter, .. }) = self.huddle.take() else {
            return;
        };
        let waiting = if emitter.has_waiting() {
            WaitingHuddle::Held(emitter)
        } else {
            WaitingHuddle::Stored(Resume {
                reader: emitter.state().clone(),
                admission: emitter.admission(),
            })
        };
        // One huddle waits at a time; an older waiting one is over.
        self.discard_resume();
        self.resume = Some(waiting);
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
