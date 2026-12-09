//! What the detectors see of each call: the caption row and the capture problem rows under a live
//! call's status line, and the tally of a call they hold as ended. Each read takes the call's
//! snapshot from the detector feed and replaces the last read, so the menu keeps no detector state
//! of its own. The feed is read every second, so the last caption's age moves while the menu is
//! open.

use jiff::{SignedDuration, Timestamp};
use lifefs_detectors::{
    CallPhase as DetectorPhase, CallSnapshot, CaptionSource, CaptionSourceReport, CaptionState,
    HuddleHealth, HuddleHealthReport, Problem, TraceKey,
};

use super::{CallNow, Feed, LiveCallRow, TrayState, text};
use crate::call_permissions::CallPermission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallWatch {
    /// The detectors hold no open call for it: none of its lines reached them, or this Mac does
    /// not capture it.
    Unwatched,
    Watched {
        captions: CaptionRow,
        /// Lowest layer first.
        capture_problems: Vec<CaptureProblemRow>,
    },
    /// The detectors hold the call as ended. A live call shows no rows for it: its problems
    /// ended with it.
    Ended(CallTally),
}

/// What an ended call got, for the Recent calls rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallTally {
    pub caption_count: u64,
    pub ended_at: Timestamp,
    pub problems: ProblemHistory,
}

/// Whether any detector raised a problem during the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemHistory {
    NoneRaised,
    SomeRaised,
}

/// The caption row, from the caption detector's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionRow {
    /// No caption arrived since the call opened.
    Waiting {
        since: Timestamp,
    },
    Recording {
        tally: CaptionTally,
        note: CaptionNote,
    },
    Problem {
        problem: Problem,
        tally: CaptionTally,
    },
    StoppedByUser {
        tally: CaptionTally,
    },
}

/// How many captions the call got, and how long ago the last one reached the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionTally {
    NoneYet,
    Counted {
        count: u64,
        last_age: SignedDuration,
    },
}

/// Where the captions come from, when that is worth saying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionNote {
    /// The Meet caption channel, a healthy huddle reader, or a source not reported yet.
    Unremarkable,
    /// The Meet page's captions on screen, read when the caption channel gives none.
    FromThePage,
    /// The huddle reader found only part of the window.
    PartlyRead,
    /// The huddle reader's layout profile was not tested on this Slack version.
    UntestedSlackVersion,
}

/// A capture problem in view, and when its outage began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureProblemRow {
    pub problem: Problem,
    pub since: Timestamp,
}

impl CallWatch {
    /// The watch of the first open call among `snapshots` at `now`. With none open, the tally
    /// of the ended ones: a call this Mac captured under more than one call key has a snapshot
    /// for each.
    #[must_use]
    pub fn of(snapshots: impl IntoIterator<Item = CallSnapshot>, now: Timestamp) -> Self {
        let snapshots: Vec<CallSnapshot> = snapshots.into_iter().collect();
        let Some(snapshot) = snapshots
            .iter()
            .find(|snapshot| snapshot.phase == DetectorPhase::Open)
        else {
            return CallTally::of(&snapshots).map_or(Self::Unwatched, Self::Ended);
        };
        let tally = CaptionTally::of(snapshot, now);
        let captions = match snapshot.caption_state {
            CaptionState::Waiting => CaptionRow::Waiting {
                since: snapshot.opened_at,
            },
            CaptionState::Recording => CaptionRow::Recording {
                tally,
                note: CaptionNote::of(snapshot),
            },
            CaptionState::Problem(problem) => CaptionRow::Problem { problem, tally },
            CaptionState::Stopped => CaptionRow::StoppedByUser { tally },
        };
        Self::Watched {
            captions,
            capture_problems: snapshot
                .capture_problems
                .iter()
                .map(|open| CaptureProblemRow {
                    problem: open.problem,
                    since: open.since,
                })
                .collect(),
        }
    }

    /// Whether a caption or capture problem is in view: the menu bar icon turns amber. The
    /// refusal of a permission no call needs still shows as a row, but leaves the icon as it is.
    #[must_use]
    pub fn has_problem(&self) -> bool {
        match self {
            Self::Unwatched | Self::Ended(_) => false,
            Self::Watched {
                captions,
                capture_problems,
            } => {
                capture_problems.iter().any(|open| {
                    CallPermission::refused_by(open.problem)
                        .is_none_or(CallPermission::has_required_use)
                }) || match captions {
                    CaptionRow::Problem { .. } => true,
                    CaptionRow::Waiting { .. }
                    | CaptionRow::Recording { .. }
                    | CaptionRow::StoppedByUser { .. } => false,
                }
            }
        }
    }

    /// The caption row, then a row for each capture problem, without a permission refusal that
    /// `refusals_shown` already gives a row. `clock` writes a time with its zone.
    pub(super) fn rows(
        &self,
        refusals_shown: &[CallPermission],
        clock: impl Fn(Timestamp) -> String,
    ) -> Vec<String> {
        match self {
            Self::Unwatched | Self::Ended(_) => Vec::new(),
            Self::Watched {
                captions,
                capture_problems,
            } => std::iter::once(text::captions(*captions, &clock))
                .chain(
                    capture_problems
                        .iter()
                        .filter(|open| {
                            CallPermission::refused_by(open.problem)
                                .is_none_or(|refused| !refusals_shown.contains(&refused))
                        })
                        .map(|open| text::capture_problem(open.problem, &clock(open.since))),
                )
                .collect(),
        }
    }
}

impl CallTally {
    /// The tally of the calls among `snapshots` the detectors hold as ended: their captions
    /// added up, the last end, and whether any raised a problem. `None` when none has ended.
    fn of(snapshots: &[CallSnapshot]) -> Option<Self> {
        snapshots
            .iter()
            .filter_map(|snapshot| match snapshot.phase {
                DetectorPhase::Ended { at } => Some(Self {
                    caption_count: snapshot.caption_count,
                    ended_at: at,
                    problems: if snapshot.history.is_empty() {
                        ProblemHistory::NoneRaised
                    } else {
                        ProblemHistory::SomeRaised
                    },
                }),
                DetectorPhase::Open => None,
            })
            .reduce(|kept, next| Self {
                caption_count: kept.caption_count.saturating_add(next.caption_count),
                ended_at: kept.ended_at.max(next.ended_at),
                problems: match (kept.problems, next.problems) {
                    (ProblemHistory::NoneRaised, ProblemHistory::NoneRaised) => {
                        ProblemHistory::NoneRaised
                    }
                    (ProblemHistory::SomeRaised, _) | (_, ProblemHistory::SomeRaised) => {
                        ProblemHistory::SomeRaised
                    }
                },
            })
    }
}

impl CaptionTally {
    fn of(snapshot: &CallSnapshot, now: Timestamp) -> Self {
        match (snapshot.caption_count, snapshot.caption_flow.last_at()) {
            (0, _) | (_, None) => Self::NoneYet,
            (count, Some(last_at)) => Self::Counted {
                count,
                // A caption stamped by a clock ahead of this one is a caption of now.
                last_age: now.duration_since(last_at).max(SignedDuration::ZERO),
            },
        }
    }
}

impl CaptionNote {
    fn of(snapshot: &CallSnapshot) -> Self {
        match (snapshot.caption_source, snapshot.huddle_health) {
            (CaptionSourceReport::Reported(CaptionSource::Dom), _) => Self::FromThePage,
            (_, HuddleHealthReport::Judged(HuddleHealth::Degraded)) => Self::PartlyRead,
            (_, HuddleHealthReport::Judged(HuddleHealth::Untested)) => Self::UntestedSlackVersion,
            (
                CaptionSourceReport::Reported(CaptionSource::Channel | CaptionSource::Neither)
                | CaptionSourceReport::Unreported,
                HuddleHealthReport::Judged(
                    HuddleHealth::Healthy | HuddleHealth::CaptionsOff | HuddleHealth::Broken,
                )
                | HuddleHealthReport::Unjudged,
            ) => Self::Unremarkable,
        }
    }
}

impl CallNow {
    fn calls_mut(&mut self) -> impl Iterator<Item = &mut LiveCallRow> {
        let (first, others) = match self {
            Self::Idle => (None, [].as_mut_slice()),
            Self::Live { first, others } => (Some(&mut **first), others.as_mut_slice()),
        };
        first.into_iter().chain(others)
    }
}

impl TrayState {
    /// Reads each live call's watch again, `watch_of` its detector traces.
    pub fn show_watches(&mut self, watch_of: impl Fn(&[TraceKey]) -> CallWatch) {
        let shown = match &mut self.call {
            Feed::Read(call) => Some(call),
            Feed::Loading | Feed::Failed(_) => None,
        };
        for live in shown
            .into_iter()
            .chain([&mut self.last_live, &mut self.last_listed])
            .flat_map(CallNow::calls_mut)
        {
            live.watch = watch_of(&live.traces);
        }
        self.show_ended_watches(&watch_of);
    }

    /// Whether `show_watches` has a row to change: a live call with a detector trace, or an ended
    /// call whose tally has not come. With none, the feed has nothing to show the menu.
    #[must_use]
    pub fn is_watching_calls(&self) -> bool {
        let shown = match &self.call {
            Feed::Read(call) => Some(call),
            Feed::Loading | Feed::Failed(_) => None,
        };
        let is_live_watched = shown
            .into_iter()
            .chain([&self.last_live, &self.last_listed])
            .flat_map(CallNow::calls)
            .any(|live| !live.traces.is_empty());
        is_live_watched || self.is_awaiting_tally()
    }

    /// Whether a live call the menu shows has a problem in view.
    #[must_use]
    pub fn has_call_problem(&self) -> bool {
        match &self.call {
            Feed::Read(call) => call.calls().any(|live| live.watch.has_problem()),
            Feed::Loading | Feed::Failed(_) => false,
        }
    }
}
