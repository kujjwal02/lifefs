//! The pause of a device source (decision 72): whether lifefs may start a new call from it. A
//! pause never reaches inside a call. A call that started before the pause records to its end,
//! and a call that started during it records nothing, even after a resume. The Mac that records
//! the source owns this state; one pure [`SourcePause::step`] moves it.
//!
//! The state keeps the last pause span after a resume, so a call start that reaches the check
//! late (a tab queue across a host outage) is still judged by when the call started.

use jiff::Timestamp;

/// Whether the user paused new calls from one device source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourcePause {
    /// The user never paused the source on this Mac.
    NeverPaused,
    /// New calls do not start from `since` on.
    Paused { since: Timestamp },
    /// New calls start again. A call that started in the last pause stays unrecorded.
    Resumed {
        paused_at: Timestamp,
        resumed_at: Timestamp,
    },
}

/// What the user asked, with the time of the click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourcePauseEvent {
    Pause { at: Timestamp },
    Resume { at: Timestamp },
}

/// What the one check at call start decided. It holds for the call's whole life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallAdmission {
    Record,
    /// The call started while its source was paused. lifefs records none of it.
    Decline,
}

/// A pause of a paused source, or a resume of a source that is not paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("source pause event {event} is not legal in state {state}")]
pub struct SourcePauseTransitionError {
    pub state: &'static str,
    pub event: &'static str,
}

impl SourcePause {
    /// The state's name, for errors and the stored `state` column.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::NeverPaused => "never_paused",
            Self::Paused { .. } => "paused",
            Self::Resumed { .. } => "resumed",
        }
    }

    #[must_use]
    pub const fn is_paused(&self) -> bool {
        match self {
            Self::Paused { .. } => true,
            Self::NeverPaused | Self::Resumed { .. } => false,
        }
    }

    /// The next state. Only a pause of a source that records and a resume of a paused one move.
    ///
    /// # Errors
    ///
    /// Returns [`SourcePauseTransitionError`] for any other pair.
    pub const fn step(self, event: SourcePauseEvent) -> Result<Self, SourcePauseTransitionError> {
        match (self, event) {
            (Self::NeverPaused | Self::Resumed { .. }, SourcePauseEvent::Pause { at }) => {
                Ok(Self::Paused { since: at })
            }
            (Self::Paused { since }, SourcePauseEvent::Resume { at }) => Ok(Self::Resumed {
                paused_at: since,
                resumed_at: at,
            }),
            (Self::Paused { .. }, SourcePauseEvent::Pause { .. })
            | (Self::NeverPaused | Self::Resumed { .. }, SourcePauseEvent::Resume { .. }) => {
                Err(SourcePauseTransitionError {
                    state: self.name(),
                    event: event.name(),
                })
            }
        }
    }

    /// Whether a call that started at `started_at` may record. A start inside the current pause,
    /// or inside the last one, is declined; any other start records.
    #[must_use]
    pub fn admits(&self, started_at: Timestamp) -> CallAdmission {
        let is_declined = match *self {
            Self::NeverPaused => false,
            Self::Paused { since } => started_at >= since,
            Self::Resumed {
                paused_at,
                resumed_at,
            } => paused_at <= started_at && started_at < resumed_at,
        };
        if is_declined {
            CallAdmission::Decline
        } else {
            CallAdmission::Record
        }
    }
}

impl SourcePauseEvent {
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Pause { .. } => "pause",
            Self::Resume { .. } => "resume",
        }
    }
}
