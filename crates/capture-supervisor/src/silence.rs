//! The silence watchdog, on fresh observed levels only, never on missing data or paused time.
//! Both stems quiet for five minutes is one warning; the call audio stem quiet for one minute is
//! another, since a call that plays nothing usually means the wrong output device.
//! It runs on the helper's clock: a stretch lasts as many `AUDIO_HEARTBEAT_INTERVAL`s as it has
//! heartbeats, so a late read in the supervisor neither ends nor stretches it. A heartbeat whose
//! index does not follow the last one ends the stretch, since the ones between are missing.
//! A stem level of `Unmeasured` ends it too: the stem wrote nothing in that interval, or wrote
//! silence for a gap. A stem with `NoFile` ends it as well: no level was measured, and a denied
//! permission, the usual cause, raises its own warning.
//! A pause, a resume, a sleep and a helper restart `reset` the watchdog; each `start` also
//! numbers its heartbeats from 1 again. A segment rotation does not: the heartbeats and their
//! index go on across it, and a stem quiet on both sides of it stays quiet.

use std::time::Duration;

use capture_protocol::{AUDIO_HEARTBEAT_INTERVAL, StemLevel};

/// A stem at or below this linear peak is silent.
const SILENT_PEAK: f64 = 0.01;
/// Both stems silent for this long raises `BothStems`.
const BOTH_STEMS_LIMIT: Duration = Duration::from_secs(300);
/// The remote stem silent for this long raises `SystemAudio`.
const SYSTEM_AUDIO_LIMIT: Duration = Duration::from_secs(60);

/// A warning the watchdog raises once per quiet stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SilenceWarning {
    BothStems,
    SystemAudio,
}

/// Whether one quiet stretch is open and has raised its warning. Indexes are heartbeat indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stretch {
    /// No quiet stretch is open.
    Loud,
    /// Quiet in every heartbeat from `first` to `last`.
    Quiet { first: u32, last: u32 },
    /// The warning of this stretch was raised; it is still quiet up to `last`.
    Warned { last: u32 },
}

/// One quiet stretch and the length that raises its warning.
#[derive(Debug, Clone, Copy)]
struct QuietRun {
    stretch: Stretch,
    limit: Duration,
}

impl QuietRun {
    const fn new(limit: Duration) -> Self {
        Self {
            stretch: Stretch::Loud,
            limit,
        }
    }

    /// Takes heartbeat `index`. True once, when the stretch reaches the limit.
    fn observe(&mut self, index: u32, is_quiet: bool) -> bool {
        if !is_quiet {
            self.stretch = Stretch::Loud;
            return false;
        }
        let follows = |last: u32| last.checked_add(1) == Some(index);
        match self.stretch {
            Stretch::Quiet { first, last } if follows(last) => {
                let heartbeats = index.saturating_sub(first).saturating_add(1);
                let is_due = AUDIO_HEARTBEAT_INTERVAL.saturating_mul(heartbeats) >= self.limit;
                self.stretch = if is_due {
                    Stretch::Warned { last: index }
                } else {
                    Stretch::Quiet { first, last: index }
                };
                is_due
            }
            Stretch::Warned { last } if follows(last) => {
                self.stretch = Stretch::Warned { last: index };
                false
            }
            // A loud stretch ended, or heartbeats went missing: a new stretch starts here.
            Stretch::Loud | Stretch::Quiet { .. } | Stretch::Warned { .. } => {
                self.stretch = Stretch::Quiet {
                    first: index,
                    last: index,
                };
                false
            }
        }
    }
}

/// The watchdog of one capture. `reset` it at a pause, a resume and a helper restart.
#[derive(Debug)]
pub(crate) struct Silence {
    both_stems: QuietRun,
    system_audio: QuietRun,
}

impl Silence {
    pub(crate) const fn new() -> Self {
        Self {
            both_stems: QuietRun::new(BOTH_STEMS_LIMIT),
            system_audio: QuietRun::new(SYSTEM_AUDIO_LIMIT),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Takes the levels of heartbeat `index`. Returns each warning whose stretch reached its
    /// limit with this heartbeat.
    pub(crate) fn observe(
        &mut self,
        index: u32,
        mic: StemLevel,
        remote: StemLevel,
    ) -> Vec<SilenceWarning> {
        let is_remote_quiet = is_silent(remote);
        let mut warnings = Vec::new();
        if self
            .both_stems
            .observe(index, is_silent(mic) && is_remote_quiet)
        {
            warnings.push(SilenceWarning::BothStems);
        }
        if self.system_audio.observe(index, is_remote_quiet) {
            warnings.push(SilenceWarning::SystemAudio);
        }
        warnings
    }
}

/// A stem with no file and an unmeasured interval are missing data, so they end the stretch. A
/// level that is not a number counts as sound, so bad data never raises a warning.
fn is_silent(level: StemLevel) -> bool {
    match level {
        StemLevel::NoFile | StemLevel::Unmeasured => false,
        StemLevel::Measured { peak_dbfs, .. } => {
            let peak = 10_f64.powf(peak_dbfs / 20.0);
            peak.is_finite() && peak <= SILENT_PEAK
        }
    }
}
