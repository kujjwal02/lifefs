//! Whether a stem delivers sound or only zeros, from the level lines.

use jiff::{SignedDuration, Timestamp};

use crate::context::CallContext;

/// JSON has no minus infinity, so the writer uses a finite silence level.
const DIGITAL_SILENCE_DBFS: f64 = stem_writer::SILENCE_DBFS;

/// When a run of zeros is a problem.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SilenceRule {
    pub(crate) limit: SignedDuration,
    /// The run counts only when the user spoke this long in it.
    pub(crate) speech_needed_s: f64,
}

/// A run of level lines whose stem read digital silence.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ZeroRun {
    since: Timestamp,
    /// The user's speech in the run.
    speech_s: f64,
}

/// A stem's samples.
///
/// | From | Level line | To |
/// |---|---|---|
/// | any | `Level` with no level for the stem | unchanged |
/// | any | `Level` with a peak above digital silence | `Sounding` |
/// | any | `Restarted` | `Sounding` |
/// | `Sounding` | `Level` at digital silence | `Zeros`, the run starts |
/// | `Zeros`, `ZerosOverLimit` | `Level` at digital silence, run under the rule | `Zeros` |
/// | `Zeros`, `ZerosOverLimit` | `Level` at digital silence, run meets the rule | `ZerosOverLimit` |
#[derive(Debug, Clone, Copy)]
pub(crate) enum StemSamples {
    Sounding,
    Zeros(ZeroRun),
    /// The run lasted the rule's limit, with the speech it needs.
    ZerosOverLimit(ZeroRun),
}

/// What moves a stem's [`StemSamples`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum SamplesEvent {
    /// One level line stamped `at`. `peak_dbfs` is `None` when the stem has no measured level.
    Level {
        peak_dbfs: Option<f64>,
        speech_s: f64,
        at: Timestamp,
        rule: SilenceRule,
    },
    /// The stream is a new one: it reopened, changed device, or woke from sleep.
    Restarted,
}

impl StemSamples {
    /// The samples after `event`. Pure.
    pub(crate) fn step(self, event: SamplesEvent, context: &CallContext<'_>) -> Self {
        let SamplesEvent::Level {
            peak_dbfs,
            speech_s,
            at,
            rule,
        } = event
        else {
            return Self::Sounding;
        };
        let Some(peak_dbfs) = peak_dbfs else {
            return self;
        };
        if peak_dbfs > DIGITAL_SILENCE_DBFS {
            return Self::Sounding;
        }
        let run = match self {
            Self::Sounding => ZeroRun {
                since: at,
                speech_s,
            },
            Self::Zeros(run) | Self::ZerosOverLimit(run) => ZeroRun {
                since: run.since,
                speech_s: run.speech_s + speech_s,
            },
        };
        if context.elapsed(run.since, at) >= rule.limit && run.speech_s >= rule.speech_needed_s {
            Self::ZerosOverLimit(run)
        } else {
            Self::Zeros(run)
        }
    }

    pub(crate) fn is_over_limit(self) -> bool {
        match self {
            Self::ZerosOverLimit(_) => true,
            Self::Sounding | Self::Zeros(_) => false,
        }
    }
}
