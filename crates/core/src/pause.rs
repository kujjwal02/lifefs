//! The pause of a device source (decision 72): whether lifefs may start a new call from it. A
//! pause never reaches inside a call. A call that started before the pause records to its end,
//! and a call that started during it records nothing, even after a resume. The Mac that records
//! the source owns this state; one pure [`SourcePause::step`] moves it.
//!
//! The state keeps each closed pause span after a resume, so a call start that reaches the check
//! late (a tab queue across a host outage) is judged by the span it fell in, even after a second
//! pause. The store prunes spans that no call start can reach any more.

use jiff::Timestamp;

/// One pause the user resumed: new calls that started in `[paused_at, resumed_at)` record nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseSpan {
    pub paused_at: Timestamp,
    pub resumed_at: Timestamp,
}

/// Whether the user paused new calls from one device source. `earlier` holds the closed pause
/// spans the store still keeps, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourcePause {
    /// New calls record, except one that started inside an earlier span.
    Recording { earlier: Vec<PauseSpan> },
    /// New calls do not start from `since` on.
    Paused {
        since: Timestamp,
        earlier: Vec<PauseSpan>,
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
    /// A source the user never paused on this Mac, or whose spans were all pruned.
    pub const NEVER_PAUSED: Self = Self::Recording {
        earlier: Vec::new(),
    };

    /// The state's name, for errors.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Recording { .. } => "recording",
            Self::Paused { .. } => "paused",
        }
    }

    #[must_use]
    pub const fn is_paused(&self) -> bool {
        match self {
            Self::Paused { .. } => true,
            Self::Recording { .. } => false,
        }
    }

    /// The next state. Only a pause of a source that records and a resume of a paused one move.
    /// A resume keeps the closed span in `earlier`.
    ///
    /// # Errors
    ///
    /// Returns [`SourcePauseTransitionError`] for any other pair.
    pub fn step(self, event: SourcePauseEvent) -> Result<Self, SourcePauseTransitionError> {
        match (self, event) {
            (Self::Recording { earlier }, SourcePauseEvent::Pause { at }) => {
                Ok(Self::Paused { since: at, earlier })
            }
            (Self::Paused { since, mut earlier }, SourcePauseEvent::Resume { at }) => {
                earlier.push(PauseSpan {
                    paused_at: since,
                    resumed_at: at,
                });
                Ok(Self::Recording { earlier })
            }
            (state @ Self::Paused { .. }, SourcePauseEvent::Pause { .. })
            | (state @ Self::Recording { .. }, SourcePauseEvent::Resume { .. }) => {
                Err(SourcePauseTransitionError {
                    state: state.name(),
                    event: event.name(),
                })
            }
        }
    }

    /// Whether a call that started at `started_at` may record. A start inside the current pause,
    /// or inside any kept earlier span, is declined; any other start records.
    #[must_use]
    pub fn admits(&self, started_at: Timestamp) -> CallAdmission {
        let (current_since, earlier) = match self {
            Self::Recording { earlier } => (None, earlier),
            Self::Paused { since, earlier } => (Some(*since), earlier),
        };
        let is_declined = current_since.is_some_and(|since| started_at >= since)
            || earlier
                .iter()
                .any(|span| span.paused_at <= started_at && started_at < span.resumed_at);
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
