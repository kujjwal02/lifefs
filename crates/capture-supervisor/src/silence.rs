//! The silence watchdog, on fresh observed levels only, never on missing data or paused time.
//! Both stems quiet for five minutes is one warning; the call audio stem quiet for one minute is
//! another, since a call that plays nothing usually means the wrong output device.
//! A pause, a resume, a sleep and a helper restart `reset` the watchdog. A segment rotation does
//! not: the heartbeats go on across it, and a stem quiet on both sides of it stays quiet.

use std::time::Duration;

use capture_protocol::{AUDIO_HEARTBEAT_INTERVAL, StemLevel};

/// A stem at or below this linear peak is silent.
const SILENT_PEAK: f64 = 0.01;
/// Both stems silent for this long raises `BothStems`.
const BOTH_STEMS_LIMIT_MS: u64 = 300_000;
/// The remote stem silent for this long raises `SystemAudio`.
const SYSTEM_AUDIO_LIMIT_MS: u64 = 60_000;
/// Heartbeats in a row that may go missing inside one stretch. The supervisor stamps each
/// heartbeat when it reads it, so the gap between two jitters around the interval; this
/// headroom keeps a late heartbeat from ending the stretch.
const MISSED_HEARTBEATS_ALLOWED: u32 = 2;
/// Two observations further apart than this are not one stretch.
const FRESH_GAP: Duration = AUDIO_HEARTBEAT_INTERVAL.saturating_mul(MISSED_HEARTBEATS_ALLOWED + 1);

/// A warning the watchdog raises once per quiet stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SilenceWarning {
    BothStems,
    SystemAudio,
}

/// Whether one quiet stretch has raised its warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stretch {
    /// No quiet stretch is open.
    Loud,
    /// Quiet since `since_ms`.
    Quiet { since_ms: u64 },
    /// The warning of this stretch was raised.
    Warned,
}

/// One quiet stretch and the length that raises its warning.
#[derive(Debug, Clone, Copy)]
struct QuietRun {
    stretch: Stretch,
    limit_ms: u64,
}

impl QuietRun {
    const fn new(limit_ms: u64) -> Self {
        Self {
            stretch: Stretch::Loud,
            limit_ms,
        }
    }

    /// Takes one fresh observation. True once, when the stretch reaches the limit.
    fn observe(&mut self, at_ms: u64, is_quiet: bool) -> bool {
        if !is_quiet {
            self.stretch = Stretch::Loud;
            return false;
        }
        match self.stretch {
            Stretch::Loud => {
                self.stretch = Stretch::Quiet { since_ms: at_ms };
                false
            }
            Stretch::Quiet { since_ms } => {
                let is_due = at_ms.saturating_sub(since_ms) >= self.limit_ms;
                if is_due {
                    self.stretch = Stretch::Warned;
                }
                is_due
            }
            Stretch::Warned => false,
        }
    }
}

/// The watchdog of one capture. `reset` it at a pause, a resume and a helper restart.
#[derive(Debug)]
pub(crate) struct Silence {
    both_stems: QuietRun,
    system_audio: QuietRun,
    last_observed_ms: u64,
}

impl Silence {
    pub(crate) const fn new() -> Self {
        Self {
            both_stems: QuietRun::new(BOTH_STEMS_LIMIT_MS),
            system_audio: QuietRun::new(SYSTEM_AUDIO_LIMIT_MS),
            last_observed_ms: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Takes the levels of one heartbeat at `at_ms` on a monotonic clock. Returns each warning
    /// whose stretch reached its limit with this heartbeat.
    pub(crate) fn observe(
        &mut self,
        at_ms: u64,
        mic: Option<StemLevel>,
        remote: Option<StemLevel>,
    ) -> Vec<SilenceWarning> {
        let is_fresh = at_ms
            .checked_sub(self.last_observed_ms)
            .is_some_and(|gap_ms| Duration::from_millis(gap_ms) <= FRESH_GAP);
        if !is_fresh {
            self.both_stems.stretch = Stretch::Loud;
            self.system_audio.stretch = Stretch::Loud;
        }
        self.last_observed_ms = at_ms;
        let is_remote_quiet = is_silent(remote);
        let mut warnings = Vec::new();
        if self
            .both_stems
            .observe(at_ms, is_silent(mic) && is_remote_quiet)
        {
            warnings.push(SilenceWarning::BothStems);
        }
        if self.system_audio.observe(at_ms, is_remote_quiet) {
            warnings.push(SilenceWarning::SystemAudio);
        }
        warnings
    }
}

/// A stem with no file writes nothing, so it counts as silent. A level that is not a number
/// counts as sound, so bad data never raises a warning.
fn is_silent(level: Option<StemLevel>) -> bool {
    match level {
        None => true,
        Some(level) => {
            let peak = 10_f64.powf(level.peak_dbfs / 20.0);
            peak.is_finite() && peak <= SILENT_PEAK
        }
    }
}
