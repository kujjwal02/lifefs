//! The replay job: each sweep applies the stored finalize, archive and restore lines whose
//! record has not taken them, such as a line that came before its call. The purge mark is not made here: the
//! retention is a desktop setting (decision 84), so `POST /media/purge-due` marks records with
//! the number the desktop sends.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::ObservationId;
use tokio::sync::watch;

use super::{MediaReplay, MediaStore};
use crate::call_port::CallStoreError;

/// A line that waits for its call is applied at most this long after the call appears.
pub const REPLAY_SWEEP_INTERVAL: Duration = Duration::from_hours(1);

pub struct MediaReplayJob {
    pub media: Arc<dyn MediaStore>,
    pub interval: Duration,
}

impl MediaReplayJob {
    /// Sweeps every `interval` until `shutdown` flips.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let stopping = async move {
            let _stopped = shutdown.wait_for(|is_stopping| *is_stopping).await;
        };
        tokio::select! {
            () = stopping => {}
            () = self.sweep_forever() => {}
        }
    }

    async fn sweep_forever(&self) {
        let mut tick = tokio::time::interval(self.interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            match self.media.replay_media_lines().await {
                Ok(replay) => log_replay(&replay),
                // The next tick tries again.
                Err(error) => log_replay_failed(error),
            }
        }
    }
}

fn log_replay(replay: &MediaReplay) {
    if replay.applied > 0 {
        log_replayed(replay.applied);
    }
    if replay.waiting > 0 {
        log_waiting(replay.waiting);
    }
    for &observation in &replay.unreadable {
        log_unreadable_line(observation);
    }
}

fn log_replayed(applied: usize) {
    tracing::info!(
        media.line_count = applied,
        lifecycle.name = "call_media",
        "stored media lines applied to their records"
    );
}

fn log_waiting(waiting: usize) {
    tracing::info!(
        media.waiting_count = waiting,
        lifecycle.name = "call_media",
        "stored media lines still find no call or record, or the record refuses them"
    );
}

fn log_unreadable_line(observation: ObservationId) {
    tracing::warn!(
        observation.id = %observation,
        error.kind = "call_media_unreadable_line",
        "a stored media line is no call-audio line; the replay skips it"
    );
}

fn log_replay_failed(error: CallStoreError) {
    tracing::warn!(error.kind = error.kind(), "media line replay failed");
}
