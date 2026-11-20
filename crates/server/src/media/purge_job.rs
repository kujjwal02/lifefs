//! The purge job (decision D2): 90 days after a call, when Drive holds a verified copy, the
//! server marks the call's media due for purge. It runs only while the setting
//! `media.purge_enabled` is on, and the setting starts off. The mark is the `PurgeDue` event
//! through `core::call_media::step`, which accepts it from `Archived` only, so a call with no
//! verified archive is never marked. The job deletes nothing: the desktop reads the marked
//! records and deletes the files. Each sweep first applies the stored finalize and archive lines
//! whose record has not taken them, such as a line that came before its call.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::ObservationId;
use lifefs_settings::SettingsService;
use lifefs_store::Store;
use tokio::sync::watch;

use super::{MediaReplay, MediaStore};
use crate::call_port::CallStoreError;

/// How long a call's media stays on the Mac after the call (decision D2).
pub const MEDIA_RETENTION_DAYS: u32 = 90;

/// The retention is counted in days, so an hourly sweep marks a record at most an hour late.
pub const PURGE_SWEEP_INTERVAL: Duration = Duration::from_hours(1);

pub struct MediaPurgeJob {
    pub media: Arc<dyn MediaStore>,
    pub settings: Arc<SettingsService<Store>>,
    pub interval: Duration,
}

impl MediaPurgeJob {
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
            self.sweep().await;
        }
    }

    async fn sweep(&self) {
        // The replay runs whatever the purge switch says: it only applies lines the desktop sent.
        match self.media.replay_media_lines().await {
            Ok(replay) => log_replay(&replay),
            Err(error) => log_replay_failed(error),
        }
        // Settings that cannot be read count as off: an unreadable switch marks nothing.
        let Ok(settings) = self.settings.settings().await else {
            log_settings_unreadable();
            return;
        };
        if !settings.media.purge_enabled {
            return;
        }
        match self.media.mark_media_purge_due(MEDIA_RETENTION_DAYS).await {
            Ok(sweep) => {
                if !sweep.marked.is_empty() {
                    log_marked(sweep.marked.len());
                }
                if !sweep.refused.is_empty() {
                    log_mark_refused(sweep.refused.len());
                }
            }
            // The next tick tries again.
            Err(error) => log_sweep_failed(error),
        }
    }
}

fn log_marked(count: usize) {
    tracing::info!(
        call.count = count,
        lifecycle.name = "call_media",
        lifecycle.to = "purged",
        "call media marked due for purge"
    );
}

fn log_mark_refused(count: usize) {
    tracing::warn!(
        call.count = count,
        lifecycle.name = "call_media",
        lifecycle.from = "archived",
        lifecycle.event = "purge_due",
        "the call media lifecycle refused a purge mark; the files stay"
    );
}

fn log_replay(replay: &MediaReplay) {
    if replay.applied > 0 || replay.waiting > 0 {
        log_replayed(replay.applied, replay.waiting);
    }
    for &observation in &replay.unreadable {
        log_unreadable_line(observation);
    }
}

fn log_replayed(applied: usize, waiting: usize) {
    tracing::info!(
        media.line_count = applied,
        media.waiting_count = waiting,
        lifecycle.name = "call_media",
        "stored media lines applied to their records"
    );
}

fn log_unreadable_line(observation: ObservationId) {
    tracing::warn!(
        observation.id = %observation,
        error.kind = "corrupt",
        "a stored media line is no call-audio line; the replay skips it"
    );
}

fn log_replay_failed(error: CallStoreError) {
    tracing::warn!(error.kind = error.kind(), "media line replay failed");
}

fn log_settings_unreadable() {
    tracing::warn!(
        error.kind = "settings_unreadable",
        "media purge sweep skipped; the settings could not be read"
    );
}

fn log_sweep_failed(error: CallStoreError) {
    tracing::warn!(error.kind = error.kind(), "media purge sweep failed");
}
