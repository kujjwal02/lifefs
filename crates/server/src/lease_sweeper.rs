//! Steps leases that ran out, so `lifefs jobs` never shows a dead worker's job as running.
//! `lease_next` also catches an expired lease when it takes the job, but only for kinds some
//! worker runs; this sweep covers every job.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::PipelineVersion;
use tokio::sync::watch;

use crate::store_port::{ServerStore, StoreError};

/// Half of `LEASE_DURATION` (2 min, decision 25). A job whose worker died reads `leased` for at
/// most 1 min past its lease, under 3 min after the last renewal. The sweep is one indexed
/// query, so once a minute costs nothing; a sweep per 30 s renewal would add no accuracy that
/// a person reading the job list notices.
pub const LEASE_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

pub struct LeaseSweeper {
    pub store: Arc<dyn ServerStore>,
    /// Recorded on a job that fails because its leases kept running out.
    pub pipeline_version: PipelineVersion,
    pub interval: Duration,
}

impl LeaseSweeper {
    /// Sweeps every `interval` until `shutdown` turns true.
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
        loop {
            tick.tick().await;
            match self.store.expire_leases(&self.pipeline_version).await {
                Ok(0) => {}
                Ok(count) => log_swept(count),
                // The next tick tries again; `lease_next` still catches expired leases.
                Err(error) => log_sweep_failed(error),
            }
        }
    }
}

fn log_swept(count: u64) {
    tracing::info!(job.count = count, "expired job leases stepped");
}

fn log_sweep_failed(error: StoreError) {
    tracing::warn!(error.kind = error.kind(), "lease sweep failed");
}
