//! The stem watchdog, on fresh observed levels only, never on paused time. It raises two kinds
//! of warning. Silence: both stems quiet for five minutes, or the call audio stem quiet for one
//! minute, since a call that plays nothing usually means the wrong output device. Missing: a
//! stem with no file for one minute, a capture failure the user must fix.
//! It runs on the helper's clock: a stretch lasts as many `AUDIO_HEARTBEAT_INTERVAL`s as it has
//! heartbeats, so a late read in the supervisor neither ends nor stretches it. A heartbeat whose
//! index does not follow the last one ends the stretch, since the ones between are missing.
//! A quiet stretch ends at a stem level of `Unmeasured` (the stem wrote nothing in that
//! interval, or wrote silence for a gap) and at `NoFile`, which has no level and counts as
//! missing instead.
//! A pause, a resume, a sleep and a helper restart `reset` the watchdog; each `start` also
//! numbers its heartbeats from 1 again. A segment rotation does not: the heartbeats and their
//! index go on across it, and a stem quiet or missing on both sides of it stays so.

use std::time::Duration;

use capture_protocol::{AUDIO_HEARTBEAT_INTERVAL, StemLevel};

/// A stem at or below this linear peak is silent.
const SILENT_PEAK: f64 = 0.01;
/// Both stems silent for this long raises `BothStemsSilent`.
const BOTH_STEMS_LIMIT: Duration = Duration::from_secs(300);
/// The remote stem silent for this long raises `SystemAudioSilent`.
const SYSTEM_AUDIO_LIMIT: Duration = Duration::from_secs(60);
/// A stem with no file for this long raises `MicMissing` or `SystemAudioMissing`.
const MISSING_LIMIT: Duration = Duration::from_secs(60);

/// A warning the watchdog raises once per stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StemWarning {
    BothStemsSilent,
    SystemAudioSilent,
    MicMissing,
    SystemAudioMissing,
}

/// Whether one stretch is open and has raised its warning. Indexes are heartbeat indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stretch {
    /// No stretch is open: the condition did not hold at the last heartbeat.
    Closed,
    /// The condition held in every heartbeat from `first` to `last`.
    Open { first: u32, last: u32 },
    /// The warning of this stretch was raised; the condition still holds up to `last`.
    Warned { last: u32 },
}

/// One stretch of a condition, such as a quiet stem, and the length that raises its warning.
#[derive(Debug, Clone, Copy)]
struct StretchRun {
    stretch: Stretch,
    limit: Duration,
}

impl StretchRun {
    const fn new(limit: Duration) -> Self {
        Self {
            stretch: Stretch::Closed,
            limit,
        }
    }

    /// Takes heartbeat `index`. True once, when the stretch reaches the limit.
    fn observe(&mut self, index: u32, is_in_stretch: bool) -> bool {
        if !is_in_stretch {
            self.stretch = Stretch::Closed;
            return false;
        }
        let follows = |last: u32| last.checked_add(1) == Some(index);
        match self.stretch {
            Stretch::Open { first, last } if follows(last) => {
                let heartbeats = index.saturating_sub(first).saturating_add(1);
                let is_due = AUDIO_HEARTBEAT_INTERVAL.saturating_mul(heartbeats) >= self.limit;
                self.stretch = if is_due {
                    Stretch::Warned { last: index }
                } else {
                    Stretch::Open { first, last: index }
                };
                is_due
            }
            Stretch::Warned { last } if follows(last) => {
                self.stretch = Stretch::Warned { last: index };
                false
            }
            // No stretch was open, or heartbeats went missing: a new stretch starts here.
            Stretch::Closed | Stretch::Open { .. } | Stretch::Warned { .. } => {
                self.stretch = Stretch::Open {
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
pub(crate) struct StemWatch {
    both_stems: StretchRun,
    system_audio: StretchRun,
    mic_missing: StretchRun,
    system_audio_missing: StretchRun,
}

impl StemWatch {
    pub(crate) const fn new() -> Self {
        Self {
            both_stems: StretchRun::new(BOTH_STEMS_LIMIT),
            system_audio: StretchRun::new(SYSTEM_AUDIO_LIMIT),
            mic_missing: StretchRun::new(MISSING_LIMIT),
            system_audio_missing: StretchRun::new(MISSING_LIMIT),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Takes the levels of heartbeat `index`. Returns each warning whose stretch reached its
    /// limit with this heartbeat. A missing stem that `explained` covers ends its stretch, so
    /// the stretch starts again, and can warn, once the other notice no longer covers it.
    pub(crate) fn observe(
        &mut self,
        index: u32,
        mic: StemLevel,
        remote: StemLevel,
        explained: ExplainedMissing,
    ) -> Vec<StemWarning> {
        let is_remote_quiet = is_silent(remote);
        let runs = [
            (
                &mut self.both_stems,
                is_silent(mic) && is_remote_quiet,
                StemWarning::BothStemsSilent,
            ),
            (
                &mut self.system_audio,
                is_remote_quiet,
                StemWarning::SystemAudioSilent,
            ),
            (
                &mut self.mic_missing,
                is_missing(mic) && !explained.is_mic_explained,
                StemWarning::MicMissing,
            ),
            (
                &mut self.system_audio_missing,
                is_missing(remote) && !explained.is_system_audio_explained,
                StemWarning::SystemAudioMissing,
            ),
        ];
        runs.into_iter()
            .filter_map(|(run, is_due, warning)| run.observe(index, is_due).then_some(warning))
            .collect()
    }
}

/// Which missing stems another notice already explains: a mic reported unavailable, or a denied
/// permission.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExplainedMissing {
    pub(crate) is_mic_explained: bool,
    pub(crate) is_system_audio_explained: bool,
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

/// A stem has no file when its stream never opened in this segment: no permission, no device,
/// or a tap that never delivered.
const fn is_missing(level: StemLevel) -> bool {
    match level {
        StemLevel::NoFile => true,
        StemLevel::Unmeasured | StemLevel::Measured { .. } => false,
    }
}
