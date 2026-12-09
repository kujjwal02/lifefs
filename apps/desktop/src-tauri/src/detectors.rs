//! The desktop's live detector feed. One `lifefs_detectors::Host` reads the telemetry lines of the
//! app and its helpers, and every change it finds goes to the subscribers: notifications, the
//! tray and the extension's call status. A change is an edge, a notice, or a call that opened or
//! ended, which raises neither yet is news to the extension's call list. Readers ask for a call's
//! snapshot rather than keep their own copy of call state.
//!
//! The telemetry tap copies each detector line into a bounded channel as the log layer writes
//! it. The native host logs from its own process, so `host_log_lines` follows its log file and
//! offers the host's detector lines to the same channel. Once a second the tick drains the
//! channel into the host and steps every detector's deadline, so a timer fires with no new line. A tick that finds the wall clock far ahead of
//! the monotonic clock logs `host.suspended` first, so the detectors skip the sleep.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use lifefs_detectors::{CallPhase, CallSnapshot, Host, HostOutput, TraceKey, problem_lines};
use tauri::{AppHandle, Manager};

use crate::mac_calls::MacCalls;
use crate::state::DesktopState;
use telemetry::TappedLines;
use telemetry::parsed::{Line, LineError};
use tokio::sync::broadcast;

/// Slow subscribers lag and skip outputs rather than hold up the feed; each one reads the
/// current state back through `snapshot`.
const FEED_CAPACITY: usize = 256;
/// About 1 MB of lines. A second normally brings under 10.
const TAP_CAPACITY: usize = 2048;
const TICK_INTERVAL: Duration = Duration::from_secs(1);
/// A wall clock that moves this much more than the monotonic clock between two ticks means the
/// host was suspended. On macOS `Instant` stops while the host sleeps.
const SUSPEND_LIMIT: Duration = Duration::from_secs(5);
/// The ended calls the host keeps for their snapshots. An older one is forgotten.
const KEPT_ENDED_CALLS: usize = 5;

/// Whether a tick opened or ended a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCalls {
    Same,
    Moved,
}

/// Held in Tauri state. Cloning shares the same host and channel.
#[derive(Clone)]
pub struct DetectorFeed {
    host: Arc<Mutex<Host>>,
    outputs: broadcast::Sender<Arc<HostOutput>>,
}

impl DetectorFeed {
    pub fn new() -> Self {
        let (outputs, _) = broadcast::channel(FEED_CAPACITY);
        Self {
            host: Arc::new(Mutex::new(Host::new())),
            outputs,
        }
    }

    /// Every tick's news from now on, oldest first: edges, notices, or an empty output for a
    /// call that opened or ended.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<HostOutput>> {
        self.outputs.subscribe()
    }

    pub fn snapshot(&self, call: &TraceKey) -> Option<CallSnapshot> {
        self.lock().snapshot(call)
    }

    /// The calls the host holds, open or ended and not yet forgotten.
    pub fn calls(&self) -> Vec<TraceKey> {
        self.lock().calls()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Host> {
        self.host.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Feeds one tick's lines and logs the problem lines. Returns the output and whether a call
    /// opened or ended in the tick.
    fn take(&self, lines: &[Line], now: Timestamp) -> (HostOutput, OpenCalls) {
        let (output, open_calls) = {
            let mut host = self.lock();
            let open_before = host.open_calls();
            let output = host.feed(lines, now);
            forget_old_ended_calls(&mut host);
            let open_calls = if host.open_calls() == open_before {
                OpenCalls::Same
            } else {
                OpenCalls::Moved
            };
            (output, open_calls)
        };
        for edge in &output.edges {
            problem_lines::log_edge(edge);
        }
        for notice in &output.notices {
            problem_lines::log_notice(notice);
        }
        (output, open_calls)
    }

    fn publish(&self, output: HostOutput, open_calls: OpenCalls) {
        let is_news = match open_calls {
            OpenCalls::Moved => true,
            OpenCalls::Same => !output.edges.is_empty() || !output.notices.is_empty(),
        };
        if !is_news {
            return;
        }
        // No subscriber yet is fine: each one reads snapshots when it starts.
        let _unheard = self.outputs.send(Arc::new(output));
    }
}

/// Installs the telemetry tap, starts the tick and manages the feed as Tauri state. Call it in
/// setup before any reader of the feed starts.
pub fn start(app: &AppHandle) {
    let feed = DetectorFeed::new();
    match telemetry::install_line_tap(lifefs_detectors::is_detector_line, TAP_CAPACITY) {
        Ok(lines) => {
            tauri::async_runtime::spawn(run(feed.clone(), lines));
            crate::host_log_lines::start(
                app.state::<DesktopState>().dirs().logs(),
                app.state::<MacCalls>().follow(),
            );
        }
        Err(error) => tracing::error!(
            exception.message = %error,
            "the detector tap did not install, so no call problem is detected"
        ),
    }
    app.manage(feed);
}

async fn run(feed: DetectorFeed, lines: TappedLines) {
    let mut interval = tokio::time::interval(TICK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut clock = TickClock::First;
    let mut reports = TickReports::default();
    loop {
        interval.tick().await;
        let now = Moment::now();
        // Logged before the drain, so this tick's feed holds the line.
        if let Some(asleep) = clock.suspended_until(now) {
            log_host_suspended(asleep);
        }
        clock = TickClock::After { last: now };
        reports.note_tap_drops();
        let parsed = keep_parsed_lines(lines.drain(), &mut reports);
        let (output, open_calls) = feed.take(&parsed, now.timestamp);
        reports.note_refused(&output);
        feed.publish(output, open_calls);
    }
}

/// Drops the ended calls past the newest `KEPT_ENDED_CALLS`, so a long-running app does not
/// keep every call it ever saw.
fn forget_old_ended_calls(host: &mut Host) {
    let mut ended: Vec<(Timestamp, TraceKey)> = host
        .calls()
        .into_iter()
        .filter_map(|call| match host.snapshot(&call)?.phase {
            CallPhase::Ended { at } => Some((at, call)),
            CallPhase::Open => None,
        })
        .collect();
    ended.sort();
    let surplus = ended.len().saturating_sub(KEPT_ENDED_CALLS);
    for (_, call) in ended.into_iter().take(surplus) {
        host.forget(&call);
    }
}

fn keep_parsed_lines(
    tapped_lines: Vec<Result<Line, LineError>>,
    reports: &mut TickReports,
) -> Vec<Line> {
    tapped_lines
        .into_iter()
        .filter_map(|line| {
            line.inspect_err(|error| reports.note_parse_failure(error))
                .ok()
        })
        .collect()
}

/// One tick's two clocks.
#[derive(Debug, Clone, Copy)]
struct Moment {
    timestamp: Timestamp,
    instant: Instant,
}

impl Moment {
    fn now() -> Self {
        Self {
            timestamp: Timestamp::now(),
            instant: Instant::now(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum TickClock {
    First,
    After { last: Moment },
}

impl TickClock {
    /// How long the host slept since the last tick, when that passes `SUSPEND_LIMIT`.
    fn suspended_until(self, now: Moment) -> Option<Duration> {
        let Self::After { last } = self else {
            return None;
        };
        let wall_elapsed = Duration::try_from(now.timestamp.duration_since(last.timestamp)).ok()?;
        let asleep =
            wall_elapsed.saturating_sub(now.instant.saturating_duration_since(last.instant));
        (asleep > SUSPEND_LIMIT).then_some(asleep)
    }
}

fn log_host_suspended(asleep: Duration) {
    tracing::info!(
        event.name = "host.suspended",
        host.suspended_ms = u64::try_from(asleep.as_millis()).unwrap_or(u64::MAX),
        "the host was suspended"
    );
}

/// Whether a kind of failure was logged in this run. Only the first is: a broken emitter would
/// otherwise log once a second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FirstReport {
    #[default]
    Owed,
    Logged,
}

impl FirstReport {
    /// Whether this failure is the first, which marks it logged.
    pub(crate) fn take(&mut self) -> bool {
        let is_first = *self == Self::Owed;
        *self = Self::Logged;
        is_first
    }
}

/// What the tick reports about the lines it could not use.
#[derive(Debug, Default)]
struct TickReports {
    parse_failure: FirstReport,
    refused_line: FirstReport,
    /// The tap's drop count at the last tick, so a warning names only new drops.
    tap_drops_seen: u64,
}

impl TickReports {
    fn note_tap_drops(&mut self) {
        let tap_drops = telemetry::drop_counts().tap_lines;
        if tap_drops > self.tap_drops_seen {
            self.tap_drops_seen = tap_drops;
            tracing::warn!(
                telemetry.dropped.tap_lines = tap_drops,
                "the detector tap was full and dropped lines, the app's or the native host's"
            );
        }
    }

    fn note_parse_failure(&mut self, error: &LineError) {
        if self.parse_failure.take() {
            tracing::warn!(
                exception.message = %error,
                "a detector line did not parse; later ones are not logged"
            );
        }
    }

    fn note_refused(&mut self, output: &HostOutput) {
        let Some(refused) = output.refused_lines.first() else {
            return;
        };
        if self.refused_line.take() {
            tracing::warn!(
                exception.message = %refused.error,
                "the detectors refused a line; later ones are not logged"
            );
        }
    }
}
