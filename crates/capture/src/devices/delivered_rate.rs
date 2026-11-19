//! The pace the tap delivers buffers at, measured against the rate its stamps carry.

use capture::BufferStamp;

/// The delivered-rate check measures over windows of at least this much host time.
const RATE_WINDOW_NS: u64 = 2_000_000_000;
/// A window whose median buffer pace is this far from the stamps' rate is a mismatch.
const RATE_TOLERANCE: f64 = 0.02;
/// Mismatched windows in a row that count as evidence. One window can hold a route glitch.
const RATE_MISMATCH_WINDOWS: u32 = 2;

/// Measures the pace the tap delivers buffers at, against the rate its stamps carry. A tap
/// whose format listener missed a change stamps the old rate on buffers of the new one.
#[derive(Default)]
pub(crate) struct DeliveredRate {
    previous: Option<BufferStamp>,
    window_start_ns: Option<u64>,
    /// Host time per buffer over the time its frames take at the stamped rate.
    paces: Vec<f64>,
    mismatched_windows: u32,
    /// Log the next finished window at info level: the first after an open or a route change.
    is_next_window_logged: bool,
}

impl DeliveredRate {
    pub(crate) fn new() -> Self {
        Self {
            is_next_window_logged: true,
            ..Self::default()
        }
    }

    pub(crate) fn log_next_window(&mut self) {
        self.is_next_window_logged = true;
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "host-time steps and frame counts are far below 2^52"
    )]
    pub(crate) fn observe(&mut self, stamps: &[BufferStamp]) {
        for &stamp in stamps {
            let Some(previous) = self.previous.replace(stamp) else {
                self.window_start_ns = Some(stamp.host_time_ns);
                continue;
            };
            if previous.frame_count == 0 || previous.sample_rate_hz == 0 {
                continue;
            }
            let step_ns = stamp.host_time_ns.saturating_sub(previous.host_time_ns) as f64;
            let expected_ns =
                f64::from(previous.frame_count) * 1e9 / f64::from(previous.sample_rate_hz);
            self.paces.push(step_ns / expected_ns);
            let window_start_ns = *self.window_start_ns.get_or_insert(previous.host_time_ns);
            if stamp.host_time_ns.saturating_sub(window_start_ns) >= RATE_WINDOW_NS {
                self.finish_window(stamp.sample_rate_hz);
                self.window_start_ns = Some(stamp.host_time_ns);
            }
        }
    }

    fn finish_window(&mut self, stamped_rate_hz: u32) {
        let mut paces = std::mem::take(&mut self.paces);
        paces.sort_unstable_by(f64::total_cmp);
        let Some(&median) = paces.get(paces.len() / 2) else {
            return;
        };
        let delivered_hz = f64::from(stamped_rate_hz) / median;
        let is_mismatched = (median - 1.0).abs() > RATE_TOLERANCE;
        if is_mismatched {
            self.count_mismatched_window(stamped_rate_hz, delivered_hz);
        } else {
            self.count_matched_window(stamped_rate_hz, delivered_hz);
        }
        self.paces = paces;
        self.paces.clear();
    }

    fn count_mismatched_window(&mut self, stamped_rate_hz: u32, delivered_hz: f64) {
        self.mismatched_windows += 1;
        tracing::warn!(
            audio.sample_rate_hz = stamped_rate_hz,
            audio.delivered_rate_hz = delivered_hz,
            tap.mismatched_windows = self.mismatched_windows,
            "tap.rate_mismatch"
        );
    }

    fn count_matched_window(&mut self, stamped_rate_hz: u32, delivered_hz: f64) {
        self.mismatched_windows = 0;
        if std::mem::take(&mut self.is_next_window_logged) {
            tracing::info!(
                audio.sample_rate_hz = stamped_rate_hz,
                audio.delivered_rate_hz = delivered_hz,
                "tap.delivered_rate"
            );
        }
    }

    pub(crate) fn is_mismatched(&self) -> bool {
        self.mismatched_windows >= RATE_MISMATCH_WINDOWS
    }
}
