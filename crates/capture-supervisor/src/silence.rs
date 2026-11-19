//! Five minutes of observed silence on both fresh stems, not missing data or paused time.

use capture_protocol::StemLevel;

/// A stem at or below this linear peak is silent.
const SILENT_PEAK: f64 = 0.01;
/// Both stems silent for this long raises the warning.
const SILENCE_LIMIT_MS: u64 = 300_000;
/// Two observations further apart than this are not one stretch.
const FRESH_GAP_MS: u64 = 1_000;

/// Whether the quiet stretch has raised its warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stretch {
    /// No quiet stretch is open.
    Loud,
    /// Both stems are quiet since `since_ms`.
    Quiet { since_ms: u64 },
    /// The warning of this stretch was raised.
    Warned,
}

/// The watchdog of one capture. `reset` it at a pause, a resume and a helper restart.
#[derive(Debug)]
pub(crate) struct Silence {
    stretch: Stretch,
    last_observed_ms: u64,
}

impl Silence {
    pub(crate) const fn new() -> Self {
        Self {
            stretch: Stretch::Loud,
            last_observed_ms: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Takes the levels of one heartbeat at `at_ms` on a monotonic clock. Returns the length of
    /// the quiet stretch once, when it reaches the limit.
    pub(crate) fn observe(
        &mut self,
        at_ms: u64,
        mic: Option<StemLevel>,
        remote: Option<StemLevel>,
    ) -> Option<u64> {
        if at_ms < self.last_observed_ms || at_ms - self.last_observed_ms > FRESH_GAP_MS {
            self.stretch = Stretch::Loud;
        }
        self.last_observed_ms = at_ms;
        if !is_silent(mic) || !is_silent(remote) {
            self.stretch = Stretch::Loud;
            return None;
        }
        match self.stretch {
            Stretch::Loud => {
                self.stretch = Stretch::Quiet { since_ms: at_ms };
                None
            }
            Stretch::Quiet { since_ms } => {
                let quiet_ms = at_ms.saturating_sub(since_ms);
                if quiet_ms >= SILENCE_LIMIT_MS {
                    self.stretch = Stretch::Warned;
                    Some(quiet_ms)
                } else {
                    None
                }
            }
            Stretch::Warned => None,
        }
    }
}

/// A stem with no file writes nothing, so it counts as silent. A level that is not a number
/// counts as sound, so bad data never raises the warning.
fn is_silent(level: Option<StemLevel>) -> bool {
    match level {
        None => true,
        Some(level) => {
            let peak = 10_f64.powf(level.peak_dbfs / 20.0);
            peak.is_finite() && peak <= SILENT_PEAK
        }
    }
}
