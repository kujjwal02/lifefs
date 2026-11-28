//! Whether a call runs, and what a call's moments do to it.

use jiff::Timestamp;

use crate::signal::CallMoment;

/// Whether the call runs.
///
/// | From | Moment | To | Effects |
/// |---|---|---|---|
/// | `Open` | `call.started`, `call.resumed` | `Open` | |
/// | `Open` | `call.recording_stopped`, `call.recording_resumed` | `Open` | |
/// | `Open` | `call.ended` at `t` | `Ended { at: t }` | `CloseWatches`, `AnnounceEnd` |
/// | `Ended` | `call.resumed` | `Open` | `ForgetOutages` |
/// | `Ended` | `call.ended` | `Ended`, `at` kept | |
/// | `Ended` | `call.recording_stopped`, `call.recording_resumed` | `Ended` | |
/// | `Ended` | `call.started` | refused | |
///
/// A call that opens again logs its stop just before `call.resumed`, so the stop lands on an
/// ended call. A refused pair leaves the phase as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPhase {
    Open,
    /// Open problems ended with the call, and nothing is raised until it resumes.
    Ended {
        at: Timestamp,
    },
}

/// What the slot does when a phase moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhaseEffect {
    /// End every problem in view, and close the call's open spans.
    CloseWatches,
    /// Tell the user of a call that ended with no transcript.
    AnnounceEnd,
    /// Forget which problems the user heard of: a resumed call announces them again.
    ForgetOutages,
}

/// A phase has no rule for the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhaseRefusal {
    pub(crate) from: &'static str,
    pub(crate) moment: &'static str,
}

impl CallPhase {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Ended { .. } => "ended",
        }
    }

    /// The phase after `moment` at `at`, and what the slot does about it. Pure.
    ///
    /// # Errors
    ///
    /// [`PhaseRefusal`] for the pair the table refuses.
    pub(crate) fn step(
        self,
        moment: CallMoment,
        at: Timestamp,
    ) -> Result<(Self, Vec<PhaseEffect>), PhaseRefusal> {
        match (self, moment) {
            (
                Self::Open,
                CallMoment::Started
                | CallMoment::Resumed
                | CallMoment::RecordingStopped
                | CallMoment::RecordingResumed,
            )
            | (
                Self::Ended { .. },
                CallMoment::Ended | CallMoment::RecordingStopped | CallMoment::RecordingResumed,
            ) => Ok((self, Vec::new())),
            (Self::Open, CallMoment::Ended) => Ok((
                Self::Ended { at },
                vec![PhaseEffect::CloseWatches, PhaseEffect::AnnounceEnd],
            )),
            (Self::Ended { .. }, CallMoment::Resumed) => {
                Ok((Self::Open, vec![PhaseEffect::ForgetOutages]))
            }
            (Self::Ended { .. }, CallMoment::Started) => Err(PhaseRefusal {
                from: self.name(),
                moment: moment.name(),
            }),
        }
    }
}
