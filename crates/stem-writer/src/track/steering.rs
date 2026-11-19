//! Clock steering and stall detection: what a stem's drift from host time means.

/// Drift past this either way, with no stall step to explain it, is no clock skew. Behind host
/// time it is filled with silence: the first buffer after a device switch, or a stall the step
/// test missed. Ahead of host time it opens a run ahead. Cap and OBS smooth timestamps within the
/// same 70 ms.
pub(super) const DRIFT_LIMIT_NS: i128 = 70_000_000;

/// A host-time step between two stamps beyond what their sample counts explain is a stall when it
/// passes this floor. Core Audio stamps come from the device clock and jitter well under 1 ms.
pub(super) const STALL_FLOOR_NS: i128 = 4_000_000;

/// Noisy stamps raise the stall limit to this many times their mean step size, so jitter never
/// reads as a stall.
pub(super) const STALL_JITTER_FACTOR: f64 = 4.0;

/// Steps measured before the mean step size is trusted. Until then only a 70 ms step is a stall.
pub(super) const STALL_WARMUP_STEPS: u32 = 16;

/// The mean step size averages about the last 64 stamps.
pub(super) const STEP_SIZE_WEIGHT: f64 = 1.0 / 64.0;

/// Time constant of the low-pass on the drift before steering. Ten times the 20 s steering time
/// constant would slow the loop; 2 s averages about 80 stamps, which cuts ±10 ms stamp jitter to
/// a swing of a few tens of ppm.
pub(super) const DRIFT_FILTER_S: f64 = 2.0;

/// The most steering may stretch or squeeze the audio. Device clocks sit within about 100 ppm
/// of nominal; 1,000 ppm is an inaudible pitch change of 0.06 semitones.
pub(super) const STEERING_LIMIT: f64 = 0.001;

/// Steering gains on the drift in seconds. Proportional 0.05 per second gives a 20 s time
/// constant, slow enough that 1 ms of stamp jitter moves the ratio by only 50 ppm. The integral
/// gain is critically damped for it (kp squared over 4) and holds a steady skew at zero drift.
pub(super) const STEERING_PROPORTIONAL_PER_S: f64 = 0.05;
pub(super) const STEERING_INTEGRAL_PER_S2: f64 =
    STEERING_PROPORTIONAL_PER_S * STEERING_PROPORTIONAL_PER_S / 4.0;

/// A PI loop on the drift that stretches or squeezes the audio, so device clock skew never
/// builds up to a gap or a run ahead. The drift goes through a low-pass first, so stamp jitter
/// barely moves the ratio.
#[derive(Default)]
pub(super) struct ClockSteering {
    pub(super) integral_s2: f64,
    /// Steering's ratio minus 1.
    pub(super) stretch: f64,
    pub(super) last_host_ns: Option<u64>,
    /// The low-passed drift. `None` restarts the filter at the next drift.
    pub(super) filtered_drift_s: Option<f64>,
}

impl ClockSteering {
    #[expect(
        clippy::cast_precision_loss,
        reason = "drift and stamp spacing stay far below 2^52 ns"
    )]
    pub(super) fn update(&mut self, drift_ns: i128, host_ns: u64) -> f64 {
        let measured_s = drift_ns as f64 / 1e9;
        let step_s = self
            .last_host_ns
            .map_or(0.0, |last_ns| host_ns.saturating_sub(last_ns) as f64 / 1e9)
            .min(1.0);
        self.last_host_ns = Some(host_ns);
        let error_s = self.filtered_drift_s.map_or(measured_s, |filtered_s| {
            filtered_s + (measured_s - filtered_s) * step_s / (DRIFT_FILTER_S + step_s)
        });
        self.filtered_drift_s = Some(error_s);
        let integral_s2 = self.integral_s2 + error_s * step_s;
        let wanted = STEERING_PROPORTIONAL_PER_S * error_s + STEERING_INTEGRAL_PER_S2 * integral_s2;
        // Integrate only while the output is in range, so a long run ahead does not wind up.
        if wanted.abs() <= STEERING_LIMIT {
            self.integral_s2 = integral_s2;
        }
        self.stretch = wanted.clamp(-STEERING_LIMIT, STEERING_LIMIT);
        1.0 + self.stretch
    }

    /// After a jump in the drift, the filter starts again from the next drift.
    pub(super) fn restart_filter(&mut self) {
        self.filtered_drift_s = None;
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the drift stays far below 2^63 ns"
    )]
    pub(super) fn filtered_drift_ns(&self) -> Option<i128> {
        self.filtered_drift_s
            .map(|drift_s| (drift_s * 1e9).round() as i128)
    }
}

/// Tells a stall from stamp jitter by the host-time step between consecutive stamps.
#[derive(Default)]
pub(super) struct StallDetector {
    /// Mean size of the steps that were not stalls.
    pub(super) mean_step_ns: f64,
    pub(super) steps: u32,
}

impl StallDetector {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the scaled mean is capped at 70 ms"
    )]
    pub(super) fn limit_ns(&self) -> i128 {
        if self.steps < STALL_WARMUP_STEPS {
            return DRIFT_LIMIT_NS;
        }
        let scaled_ns = (self.mean_step_ns * STALL_JITTER_FACTOR).min(1e9) as i128;
        scaled_ns.clamp(STALL_FLOOR_NS, DRIFT_LIMIT_NS)
    }

    /// Whether the step is a stall. A step that is not one updates the mean step size.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a step under the limit is below 2^52 ns"
    )]
    pub(super) fn is_stall(&mut self, step_ns: i128) -> bool {
        let limit_ns = self.limit_ns();
        if step_ns > limit_ns {
            return true;
        }
        self.steps = self.steps.saturating_add(1);
        let weight = (1.0 / f64::from(self.steps)).max(STEP_SIZE_WEIGHT);
        let size_ns = step_ns.abs().min(limit_ns) as f64;
        self.mean_step_ns += (size_ns - self.mean_step_ns) * weight;
        false
    }
}
