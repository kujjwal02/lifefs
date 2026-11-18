//! Sends outbox rows to the server. A row the server stores goes `Sent`; a row it refuses for
//! good goes `Rejected`; a transport failure or a refused token returns the rest of the batch to
//! `Pending` and the drainer backs off.

use std::sync::Arc;
use std::time::Duration;

use crate::log;
use crate::outbox_port::{ClaimedUpload, OutboxId, OutboxPort, OutboxPortError, RejectReason};
use crate::server::{Refusal, ServerClient, ServerError, UploadOutcome};

const BATCH_SIZE: usize = 64;
const IDLE_WAIT: Duration = Duration::from_secs(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_mins(1);

/// The drainer's lifecycle between batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drain {
    /// The last batch was full: more rows are waiting.
    Draining,
    /// The outbox was empty or nearly so.
    Idle,
    /// The server could not be reached, or the outbox file failed, this many times in a row.
    BackingOff { failures: u32 },
    /// The server refused the device token. Waits for the user to fix the token.
    TokenRefused,
}

/// How one batch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchEnd {
    Full,
    Partial,
    Empty,
    TransportFailed,
    TokenRefused,
}

impl Drain {
    #[must_use]
    pub const fn step(self, batch: BatchEnd) -> Self {
        match (self, batch) {
            (_, BatchEnd::Full) => Self::Draining,
            (_, BatchEnd::Partial | BatchEnd::Empty) => Self::Idle,
            (_, BatchEnd::TokenRefused) => Self::TokenRefused,
            (Self::BackingOff { failures }, BatchEnd::TransportFailed) => Self::BackingOff {
                failures: failures.saturating_add(1),
            },
            (Self::Draining | Self::Idle | Self::TokenRefused, BatchEnd::TransportFailed) => {
                Self::BackingOff { failures: 1 }
            }
        }
    }

    #[must_use]
    pub fn wait(self) -> Duration {
        match self {
            Self::Draining => Duration::ZERO,
            Self::Idle => IDLE_WAIT,
            Self::BackingOff { failures } => {
                let doublings = failures.saturating_sub(1).min(6);
                FIRST_BACKOFF
                    .saturating_mul(1 << doublings)
                    .min(MAX_BACKOFF)
            }
            Self::TokenRefused => MAX_BACKOFF,
        }
    }
}

/// Drains until the app quits. `server` is read per batch, so a token added later is used.
pub async fn run(outbox: Arc<dyn OutboxPort>, server: impl Fn() -> ServerClient + Send + 'static) {
    // Only this process sends, so a row still `Sending` at start was cut off by a crash.
    if on_outbox(&outbox, OutboxPort::requeue_interrupted)
        .await
        .is_err()
    {
        log::error(
            "outbox.requeue_failed",
            "could not requeue interrupted outbox rows",
        );
    }
    let mut drain = Drain::Idle;
    loop {
        let end = drain_batch(&outbox, &server()).await;
        let next = drain.step(end);
        if next != drain {
            tracing::debug!(
                lifecycle.name = "outbox_drain",
                lifecycle.from = drain.name(),
                lifecycle.to = next.name(),
                "outbox drainer changed state"
            );
        }
        drain = next;
        tokio::time::sleep(drain.wait()).await;
    }
}

impl Drain {
    const fn name(self) -> &'static str {
        match self {
            Self::Draining => "draining",
            Self::Idle => "idle",
            Self::BackingOff { .. } => "backing_off",
            Self::TokenRefused => "token_refused",
        }
    }
}

async fn on_outbox<T: Send + 'static>(
    outbox: &Arc<dyn OutboxPort>,
    call: impl FnOnce(&dyn OutboxPort) -> Result<T, OutboxPortError> + Send + 'static,
) -> Result<T, OutboxPortError> {
    let outbox = Arc::clone(outbox);
    tokio::task::spawn_blocking(move || call(outbox.as_ref()))
        .await
        .map_err(|error| OutboxPortError(error.to_string()))?
}

async fn drain_batch(outbox: &Arc<dyn OutboxPort>, server: &ServerClient) -> BatchEnd {
    let Ok(claimed) = on_outbox(outbox, |outbox| outbox.claim_batch(BATCH_SIZE)).await else {
        log::warn("outbox.claim_failed", "could not claim outbox rows");
        return BatchEnd::TransportFailed;
    };
    if claimed.is_empty() {
        return BatchEnd::Empty;
    }
    let (sent, failure) = upload(outbox, server, &claimed).await;
    mark_sent(outbox, sent).await;
    match failure {
        Some(end) => end,
        None if claimed.len() == BATCH_SIZE => BatchEnd::Full,
        None => BatchEnd::Partial,
    }
}

/// Sends rows in order. Stops at the first transport failure and releases the rest.
async fn upload(
    outbox: &Arc<dyn OutboxPort>,
    server: &ServerClient,
    claimed: &[ClaimedUpload],
) -> (Vec<OutboxId>, Option<BatchEnd>) {
    let mut sent = Vec::with_capacity(claimed.len());
    for (index, row) in claimed.iter().enumerate() {
        match server.put_observation(&row.upload).await {
            Ok(UploadOutcome::Stored) => sent.push(row.id),
            Ok(UploadOutcome::Refused(refusal)) => reject(outbox, row, refusal).await,
            Err(error) => {
                log::warn(
                    error.kind(),
                    "outbox upload failed; rows go back to pending",
                );
                release(outbox, claimed.get(index..).unwrap_or_default()).await;
                return (sent, Some(batch_end(&error)));
            }
        }
    }
    (sent, None)
}

const fn batch_end(error: &ServerError) -> BatchEnd {
    match error {
        ServerError::Refused(_) | ServerError::NoToken => BatchEnd::TokenRefused,
        ServerError::Transport(_) | ServerError::Status(_) | ServerError::Reply(_) => {
            BatchEnd::TransportFailed
        }
    }
}

async fn mark_sent(outbox: &Arc<dyn OutboxPort>, sent: Vec<OutboxId>) {
    if !sent.is_empty()
        && on_outbox(outbox, move |outbox| outbox.mark_sent(&sent))
            .await
            .is_err()
    {
        // The rows stay `Sending` and return to `Pending` at the next start; the server takes the
        // same bytes again as a no-op.
        log::error("outbox.mark_sent_failed", "could not mark rows sent");
    }
}

async fn reject(outbox: &Arc<dyn OutboxPort>, row: &ClaimedUpload, refusal: Refusal) {
    log_rejection(row, refusal);
    let id = row.id;
    let reason = RejectReason(refusal.code().to_owned());
    if on_outbox(outbox, move |outbox| outbox.mark_rejected(id, reason))
        .await
        .is_err()
    {
        log::error(
            "outbox.mark_rejected_failed",
            "could not mark a row rejected",
        );
    }
}

fn log_rejection(row: &ClaimedUpload, refusal: Refusal) {
    tracing::warn!(
        observation.id = row.id.0,
        source.kind = row.upload.source.to_string(),
        error.kind = refusal.code(),
        "the server refused an outbox row for good"
    );
}

async fn release(outbox: &Arc<dyn OutboxPort>, rows: &[ClaimedUpload]) {
    let ids: Vec<OutboxId> = rows.iter().map(|row| row.id).collect();
    if on_outbox(outbox, move |outbox| outbox.release(&ids))
        .await
        .is_err()
    {
        log::error("outbox.release_failed", "could not release outbox rows");
    }
}
