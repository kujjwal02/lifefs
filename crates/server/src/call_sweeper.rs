//! Ends calls no source heard for `IDLE_CALL_END` (5 min): the browser quit, the Mac slept, or
//! the desktop app died without a `call_ended`. `core::call::step` refuses the idle check on a
//! call heard more recently, so the sweep interval sets only how late an idle end lands.

use std::sync::Arc;
use std::time::Duration;

use lifefs_core::PipelineVersion;
use tokio::sync::watch;

use crate::call_port::{CallStore, CallStoreError};

pub struct CallSweeper {
    pub calls: Arc<dyn CallStore>,
    pub pipeline_version: PipelineVersion,
    pub interval: Duration,
}

impl CallSweeper {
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
            match self.calls.end_idle_calls(&self.pipeline_version).await {
                Ok(0) => {}
                Ok(count) => log_ended(count),
                // The next tick tries again.
                Err(error) => log_sweep_failed(error),
            }
        }
    }
}

fn log_ended(count: u64) {
    tracing::info!(
        call.count = count,
        lifecycle.name = "call",
        lifecycle.to = "ended",
        "idle calls ended"
    );
}

fn log_sweep_failed(error: CallStoreError) {
    tracing::warn!(error.kind = error.kind(), "idle call sweep failed");
}
