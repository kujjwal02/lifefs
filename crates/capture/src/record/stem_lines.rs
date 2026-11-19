//! A stem's numbers as the CLI prints them: the status line and the closing summary.

use capture::StemLosses;
use serde::Serialize;
use stem_writer::StemProgress;

use super::feeds::RecordStem;

#[derive(Serialize)]
pub(super) struct StemLine {
    file: String,
    rate_in_hz: u32,
    samples_in: u64,
    samples_written: u64,
    duration_s: f64,
    gap_count: usize,
    gap_largest_ms: f64,
    gap_total_ms: f64,
    drift_ms: Option<f64>,
    steering_ppm: f64,
    ahead_count: usize,
    peak: f32,
    stopped_by: Option<String>,
    #[serde(flatten)]
    ring_losses: StemLosses,
}

#[derive(Serialize)]
pub(super) struct StemSummary {
    /// Host time from the file's first sample to the stop, in seconds.
    wall_s: Option<f64>,
    /// File length minus `wall_s`.
    duration_minus_wall_ms: Option<f64>,
    /// Samples the ring dropped before the writer's first drain.
    dropped_samples_at_start: u64,
    #[serde(flatten)]
    totals: StemLine,
}

impl RecordStem {
    pub(super) fn line(progress: StemProgress, peak: f32, ring_losses: StemLosses) -> StemLine {
        StemLine {
            file: progress.file,
            rate_in_hz: progress.rate_in_hz,
            samples_in: progress.samples_in,
            samples_written: progress.samples_written,
            duration_s: seconds_of_output(progress.samples_written),
            gap_count: progress.gap_count,
            gap_largest_ms: progress.gap_largest_ms,
            gap_total_ms: progress.gap_total_ms,
            drift_ms: progress.drift_ms,
            steering_ppm: progress.steering_ppm,
            ahead_count: progress.ahead_count,
            peak,
            stopped_by: progress.stopped_by,
            ring_losses,
        }
    }

    pub(super) fn status_line(&self, progress: StemProgress) -> StemLine {
        let peak = progress.peak_recent;
        Self::line(progress, peak, self.total_losses())
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "host-time spans within a call stay far below 2^52 ns"
    )]
    pub(super) fn summary(&self, progress: StemProgress, stop_host_ns: u64) -> StemSummary {
        let wall_s = progress
            .first_host_time_ns
            .map(|first_ns| stop_host_ns.saturating_sub(first_ns) as f64 / 1e9);
        let peak = progress.peak;
        let totals = Self::line(progress, peak, self.total_losses());
        StemSummary {
            wall_s,
            duration_minus_wall_ms: wall_s.map(|wall_s| (totals.duration_s - wall_s) * 1e3),
            dropped_samples_at_start: self.dropped_samples_at_start.unwrap_or(0),
            totals,
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "sample counts stay far below 2^52"
)]
fn seconds_of_output(samples: u64) -> f64 {
    samples as f64 / f64::from(stem_writer::OUTPUT_RATE_HZ)
}
