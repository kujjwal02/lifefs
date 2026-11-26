//! One detector's problem for one call, from its raise to its clear.

use jiff::Timestamp;

use crate::problem::Problem;

/// What changed in a detector's problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Raised(Problem),
    /// The detector's problem changed with no clear between.
    Changed {
        from: Problem,
        to: Problem,
    },
    Cleared(Problem),
}

/// Whether the user was told of an open problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeSent {
    Pending,
    Sent,
}

/// A problem in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Outage {
    pub(crate) problem: Problem,
    /// When the detector's outage began, kept when its problem changes.
    pub(crate) since: Timestamp,
    pub(crate) notice: NoticeSent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProblemWatch {
    Clear,
    Open(Outage),
}

impl ProblemWatch {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Open(Outage {
                notice: NoticeSent::Pending,
                ..
            }) => "open",
            Self::Open(Outage {
                notice: NoticeSent::Sent,
                ..
            }) => "open_noticed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WatchEvent {
    /// The detector's problem as it reads now.
    Seen(Option<Problem>),
    /// The open problem lasted long enough for a notification.
    Lasted,
    CallEnded,
}

impl WatchEvent {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Seen(Some(_)) => "seen_problem",
            Self::Seen(None) => "seen_clear",
            Self::Lasted => "lasted",
            Self::CallEnded => "call_ended",
        }
    }
}

/// A watch has no rule for the event in its state. The slot logs it by its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WatchRefusal {
    pub(crate) from: &'static str,
    pub(crate) event: &'static str,
}

/// The watch after `event` at `at`, and the change to report. Pure.
///
/// | From | Event | To | Change |
/// |---|---|---|---|
/// | `Clear` | `Seen(None)` | `Clear` | |
/// | `Clear` | `Seen(Some(p))` | `Open { p, since: at, Pending }` | `Raised(p)` |
/// | `Open { p }` | `Seen(Some(p))` | unchanged | |
/// | `Open { p }` | `Seen(Some(q))` | `Open { q, since kept, Pending }` | `Changed` |
/// | `Open { p }` | `Seen(None)` | `Clear` | `Cleared(p)` |
/// | `Open { Pending }` | `Lasted` | `Open { Sent }` | |
/// | `Clear`, `Open` | `CallEnded` | `Clear` | |
///
/// # Errors
///
/// [`WatchRefusal`] for `Lasted` on `Clear` or on a problem already noticed.
pub(crate) fn step(
    watch: ProblemWatch,
    event: WatchEvent,
    at: Timestamp,
) -> Result<(ProblemWatch, Option<Change>), WatchRefusal> {
    match (watch, event) {
        (ProblemWatch::Clear, WatchEvent::Seen(None) | WatchEvent::CallEnded)
        | (ProblemWatch::Open(_), WatchEvent::CallEnded) => Ok((ProblemWatch::Clear, None)),
        (ProblemWatch::Clear, WatchEvent::Seen(Some(problem))) => Ok((
            ProblemWatch::Open(Outage {
                problem,
                since: at,
                notice: NoticeSent::Pending,
            }),
            Some(Change::Raised(problem)),
        )),
        (ProblemWatch::Open(outage), WatchEvent::Seen(Some(problem))) => {
            if outage.problem == problem {
                return Ok((watch, None));
            }
            Ok((
                ProblemWatch::Open(Outage {
                    problem,
                    since: outage.since,
                    notice: NoticeSent::Pending,
                }),
                Some(Change::Changed {
                    from: outage.problem,
                    to: problem,
                }),
            ))
        }
        (ProblemWatch::Open(outage), WatchEvent::Seen(None)) => {
            Ok((ProblemWatch::Clear, Some(Change::Cleared(outage.problem))))
        }
        (
            ProblemWatch::Open(Outage {
                problem,
                since,
                notice: NoticeSent::Pending,
            }),
            WatchEvent::Lasted,
        ) => Ok((
            ProblemWatch::Open(Outage {
                problem,
                since,
                notice: NoticeSent::Sent,
            }),
            None,
        )),
        (
            ProblemWatch::Clear
            | ProblemWatch::Open(Outage {
                notice: NoticeSent::Sent,
                ..
            }),
            WatchEvent::Lasted,
        ) => Err(WatchRefusal {
            from: watch.name(),
            event: event.name(),
        }),
    }
}
