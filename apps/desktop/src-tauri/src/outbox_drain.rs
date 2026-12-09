//! Sends outbox rows to the server. What a failed upload means is decided in `upload_policy`:
//! a malformed row goes `Rejected`, a misconfigured server pauses the drainer with every row
//! `Pending`, a server outage backs the drainer off, and a row that fails on a working server
//! waits with the rest of its session while other sessions drain. The outbox keeps the order.
//! A server that stays out of reach gets one notification per wait (`network_notice`), and a
//! Meet or huddle stream the server refuses gets one "not recorded" (`refused_streams`).

mod network_notice;
mod refused_streams;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_outbox::{ClaimedUpload, Outbox, OutboxError, OutboxId, RowFault};
use tauri::AppHandle;

use self::refused_streams::RefusedStreams;
use crate::log;
use crate::server::{ServerClient, UploadOutcome};
use crate::upload_policy::{RowFailure, row_failure, row_retry_delay, server_check};

const BATCH_SIZE: usize = 64;
const IDLE_WAIT: Duration = Duration::from_secs(2);
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_mins(1);
/// A paused drainer checks again this often, so a server fixed outside the app resumes it.
const PAUSE_RECHECK: Duration = Duration::from_mins(1);
/// Sent rows age out in days, so an hourly sweep keeps the file small.
const PRUNE_EVERY: Duration = Duration::from_hours(1);

/// Why the drainer stopped sending. Each needs the user, so rows wait `Pending` meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseCause {
    /// The device token file is missing or empty.
    NoToken,
    /// Group or others can read the device token file, or another user owns it.
    TokenFileExposed,
    /// The server answered 401 or 403.
    TokenRefused,
    /// The server answered 404 or another 4xx no lifefs server sends for a valid upload: an older
    /// server, a wrong `LIFEFS_SERVER_URL`, or another program on the port.
    NotLifefs,
}

/// The drainer's lifecycle between batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drain {
    /// The last batch was full: more rows are waiting.
    Draining,
    /// No row was due.
    Idle,
    /// A batch failed `failures` times in a row, the last one for `cause`. `server_down` of those
    /// failures found the server out of reach.
    BackingOff {
        failures: u32,
        server_down: u32,
        cause: BackoffCause,
    },
    Paused {
        cause: PauseCause,
    },
}

/// Why a batch failed and the drainer backs off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackoffCause {
    /// The server could not be reached, or it or its database was down.
    ServerDown,
    /// The outbox file failed on this Mac.
    OutboxFailed,
}

/// How one batch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchEnd {
    Full,
    Partial,
    Empty,
    ServerDown,
    OutboxFailed,
    Misconfigured(PauseCause),
}

impl Drain {
    #[must_use]
    pub const fn step(self, batch: BatchEnd) -> Self {
        let cause = match batch {
            BatchEnd::Full => return Self::Draining,
            BatchEnd::Partial | BatchEnd::Empty => return Self::Idle,
            BatchEnd::Misconfigured(cause) => return Self::Paused { cause },
            BatchEnd::ServerDown => BackoffCause::ServerDown,
            BatchEnd::OutboxFailed => BackoffCause::OutboxFailed,
        };
        let new_server_down = match cause {
            BackoffCause::ServerDown => 1,
            BackoffCause::OutboxFailed => 0,
        };
        match self {
            Self::BackingOff {
                failures,
                server_down,
                ..
            } => Self::BackingOff {
                failures: failures.saturating_add(1),
                server_down: server_down.saturating_add(new_server_down),
                cause,
            },
            Self::Draining | Self::Idle | Self::Paused { .. } => Self::BackingOff {
                failures: 1,
                server_down: new_server_down,
                cause,
            },
        }
    }

    #[must_use]
    pub fn wait(self) -> Duration {
        match self {
            Self::Draining => Duration::ZERO,
            Self::Idle => IDLE_WAIT,
            Self::BackingOff { failures, .. } => {
                let doublings = failures.saturating_sub(1).min(6);
                FIRST_BACKOFF
                    .saturating_mul(1 << doublings)
                    .min(MAX_BACKOFF)
            }
            Self::Paused { .. } => PAUSE_RECHECK,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Draining => "draining",
            Self::Idle => "idle",
            Self::BackingOff { .. } => "backing_off",
            Self::Paused { .. } => "paused",
        }
    }
}

/// The drainer's state for the tray, and a way to wake it after the user fixed something.
pub struct DrainControl {
    drain: Mutex<Drain>,
    wake: tokio::sync::Notify,
}

impl Default for DrainControl {
    fn default() -> Self {
        Self {
            drain: Mutex::new(Drain::Idle),
            wake: tokio::sync::Notify::new(),
        }
    }
}

impl DrainControl {
    #[must_use]
    pub fn drain(&self) -> Drain {
        *self.drain.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the current wait, for example after a reconnect or a requeue.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    fn set(&self, drain: Drain) {
        *self.drain.lock().unwrap_or_else(PoisonError::into_inner) = drain;
    }
}

/// Drains until the app quits. `server` is read per batch, so a token added later is used.
pub async fn run(
    app: AppHandle,
    outbox: Arc<Outbox>,
    control: Arc<DrainControl>,
    server: impl Fn() -> ServerClient + Send + 'static,
) {
    // Only this process sends, so a row still `Sending` at start was cut off by a crash.
    if on_outbox(&outbox, Outbox::requeue_interrupted)
        .await
        .is_none()
    {
        log::error(
            "outbox.requeue_failed",
            "could not requeue interrupted outbox rows",
        );
    }
    let mut pruned_at: Option<std::time::Instant> = None;
    let mut refused_streams = RefusedStreams::new(app.clone());
    loop {
        if pruned_at.is_none_or(|at| at.elapsed() >= PRUNE_EVERY) {
            prune_sent(&outbox).await;
            pruned_at = Some(std::time::Instant::now());
        }
        let drain = control.drain();
        let end = drain_batch(&outbox, &server(), &mut refused_streams).await;
        let next = drain.step(end);
        // A backoff that grows stays one state in the log.
        if next.name() != drain.name() {
            log_transition(drain, next);
        }
        network_notice::follow(&app, next);
        control.set(next);
        tokio::select! {
            () = tokio::time::sleep(next.wait()) => {}
            () = control.wake.notified() => {}
        }
    }
}

async fn prune_sent(outbox: &Arc<Outbox>) {
    match on_outbox(outbox, |outbox| outbox.prune_sent(Timestamp::now())).await {
        Some(0) => {}
        Some(count) => tracing::info!(outbox.pruned_count = count, "pruned old sent outbox rows"),
        None => log::warn(
            "outbox.prune_failed",
            "could not prune old sent outbox rows",
        ),
    }
}

fn log_transition(from: Drain, to: Drain) {
    tracing::info!(
        lifecycle.name = "outbox_drain",
        lifecycle.from = from.name(),
        lifecycle.to = to.name(),
        "outbox drainer changed state"
    );
}

/// Runs one SQLite call off the async workers. `None` when the call failed or its task died.
pub(crate) async fn on_outbox<T: Send + 'static>(
    outbox: &Arc<Outbox>,
    call: impl FnOnce(&Outbox) -> Result<T, OutboxError> + Send + 'static,
) -> Option<T> {
    let outbox = Arc::clone(outbox);
    tokio::task::spawn_blocking(move || call(outbox.as_ref()))
        .await
        .ok()
        .and_then(Result::ok)
}

/// Every due row uploads, a paused source's too: a pause only keeps new calls out of the outbox,
/// so a call that started before it uploads to its end (decision 72).
async fn drain_batch(
    outbox: &Arc<Outbox>,
    server: &ServerClient,
    refused_streams: &mut RefusedStreams,
) -> BatchEnd {
    let Some(claimed) = on_outbox(outbox, move |outbox| outbox.claim_batch(BATCH_SIZE)).await
    else {
        log::warn("outbox.claim_failed", "could not claim outbox rows");
        return BatchEnd::OutboxFailed;
    };
    if claimed.is_empty() {
        return BatchEnd::Empty;
    }
    let (sent, stop) = upload(outbox, server, &claimed, refused_streams).await;
    mark_sent(outbox, sent).await;
    match stop {
        Some(end) => end,
        None if claimed.len() == BATCH_SIZE => BatchEnd::Full,
        None => BatchEnd::Partial,
    }
}

/// Sends rows in order. A failure that is not the row's own stops the batch and gives back the
/// rest with no failure counted. A row that fails on its own is deferred, and the outbox takes
/// back the rows of its session behind it.
async fn upload(
    outbox: &Arc<Outbox>,
    server: &ServerClient,
    claimed: &[ClaimedUpload],
    refused_streams: &mut RefusedStreams,
) -> (Vec<OutboxId>, Option<BatchEnd>) {
    let mut sent = Vec::with_capacity(claimed.len());
    let mut taken_back: Vec<OutboxId> = Vec::new();
    for (index, row) in claimed.iter().enumerate() {
        if taken_back.contains(&row.id) {
            continue;
        }
        let failure = match server.put_observation(&row.upload).await {
            Ok(UploadOutcome::Stored) => {
                sent.push(row.id);
                continue;
            }
            Ok(UploadOutcome::Refused(fault)) => {
                reject(outbox, row, fault).await;
                refused_streams.follow(&row.upload, fault);
                continue;
            }
            Err(error) => {
                log::warn(error.kind(), "an outbox upload failed");
                match row_failure(&error) {
                    RowFailure::Misconfigured(cause) => BatchEnd::Misconfigured(cause),
                    // Only a working server tells a row that fails from a server that is down.
                    RowFailure::Unexplained => match server_check(server).await {
                        Ok(()) => match defer(outbox, row).await {
                            Some(session_rows) => {
                                taken_back.extend(session_rows);
                                continue;
                            }
                            // The outbox file failed, so the order of the session's rows behind
                            // this one is unknown: the batch ends and backs off.
                            None => BatchEnd::OutboxFailed,
                        },
                        Err(end) => end,
                    },
                }
            }
        };
        let rest: Vec<ClaimedUpload> = claimed
            .get(index..)
            .unwrap_or_default()
            .iter()
            .filter(|rest| !taken_back.contains(&rest.id))
            .cloned()
            .collect();
        release(outbox, &rest).await;
        return (sent, Some(failure));
    }
    (sent, None)
}

async fn mark_sent(outbox: &Arc<Outbox>, sent: Vec<OutboxId>) {
    if !sent.is_empty()
        && on_outbox(outbox, move |outbox| outbox.mark_sent(&sent))
            .await
            .is_none()
    {
        // The rows stay `Sending` and return to `Pending` at the next start; the server takes the
        // same bytes again as a no-op.
        log::error("outbox.mark_sent_failed", "could not mark rows sent");
    }
}

async fn reject(outbox: &Arc<Outbox>, row: &ClaimedUpload, fault: RowFault) {
    tracing::warn!(
        observation.id = row.id.as_row(),
        source.kind = row.upload.source.to_string(),
        error.kind = fault.name(),
        "the server refused an outbox row for good"
    );
    let id = row.id;
    if on_outbox(outbox, move |outbox| outbox.mark_rejected(id, fault))
        .await
        .is_none()
    {
        log::error(
            "outbox.mark_rejected_failed",
            "could not mark a row rejected",
        );
    }
}

/// Returns the rows the outbox took back behind the deferred one, or `None` when the outbox
/// call failed.
async fn defer(outbox: &Arc<Outbox>, row: &ClaimedUpload) -> Option<Vec<OutboxId>> {
    let delay = row_retry_delay(row.failed_attempts.saturating_add(1));
    tracing::warn!(
        observation.id = row.id.as_row(),
        source.kind = row.upload.source.to_string(),
        retry.delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
        "an outbox row failed on a working server; its session waits, other sessions go on"
    );
    let id = row.id;
    let retry_at = Timestamp::now()
        .checked_add(delay)
        .unwrap_or_else(|_| Timestamp::now());
    let taken_back = on_outbox(outbox, move |outbox| outbox.defer(id, retry_at)).await;
    if taken_back.is_none() {
        log::error("outbox.defer_failed", "could not put an outbox row off");
    }
    taken_back
}

async fn release(outbox: &Arc<Outbox>, rows: &[ClaimedUpload]) {
    let ids: Vec<OutboxId> = rows.iter().map(|row| row.id).collect();
    if on_outbox(outbox, move |outbox| outbox.release(&ids))
        .await
        .is_none()
    {
        log::error("outbox.release_failed", "could not release outbox rows");
    }
}
