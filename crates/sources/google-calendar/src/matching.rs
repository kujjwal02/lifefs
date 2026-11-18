//! The calendar match: the stored event behind a call. Pure. From mc
//! `crates/pipeline/src/calendar.rs` (`Candidate::new`, `rank`:354).

use std::cmp::Reverse;

use jiff::Timestamp;
use lifefs_core::{ObservationId, Platform, Transcript};

use crate::event::{CalendarEvent, EventStatus, Invitee};
use crate::meet_code::MeetCode;

/// What matching needs to know about a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallWindow {
    pub platform: Platform,
    pub started_at: Timestamp,
    pub ended_at: Timestamp,
    /// The code of the call's Meet link, when it is a Meet call.
    pub meet_code: Option<MeetCode>,
}

impl CallWindow {
    #[must_use]
    pub fn of(transcript: &Transcript) -> Self {
        Self {
            platform: transcript.platform,
            started_at: transcript.started_at,
            ended_at: transcript.ended_at,
            meet_code: transcript
                .meeting_url
                .as_deref()
                .and_then(MeetCode::from_link),
        }
    }
}

/// The outcome of a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarMatch {
    Matched(MatchedEvent),
    Unmatched(NoMatchReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMatchReason {
    /// A huddle often starts next to a meeting it has nothing to do with, so it keeps its channel
    /// title and the people Slack showed.
    Huddle,
    NoAccount,
    NoOverlappingEvent,
}

/// The chosen event and why it won.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedEvent {
    pub observation_id: ObservationId,
    pub account: String,
    pub event_id: String,
    pub title: Option<String>,
    pub invited: Vec<Invitee>,
    pub rank: MatchRank,
    /// The rank of the runner-up, for the decision log.
    pub runner_up: Option<MatchRank>,
    /// Events that overlapped the call.
    pub candidate_count: usize,
}

/// The parts the rank compares, in order. No titles, names or emails: these say why one event won
/// and may be logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchRank {
    pub is_same_meet_code: bool,
    pub overlap_s: i64,
    pub has_meet_link: bool,
    /// The account's place in the settings list, from 0.
    pub account_rank: usize,
}

impl MatchRank {
    // Lowest wins. The same Meet code beats any overlap: two back-to-back events both overlap a
    // call that ran late, and only one is the call. Then the largest overlap, then an event with
    // a Meet link, then the account listed first.
    fn order_key(self) -> (Reverse<bool>, Reverse<i64>, Reverse<bool>, usize) {
        (
            Reverse(self.is_same_meet_code),
            Reverse(self.overlap_s),
            Reverse(self.has_meet_link),
            self.account_rank,
        )
    }
}

/// Finds the event behind `call` among `events`, the latest stored version of each event.
/// `accounts` is the signed-in account list in tie-break order; an event of an account not in it
/// is skipped. Skips all-day, cancelled and self-declined events, and events that do not overlap.
#[must_use]
pub fn match_call(
    call: &CallWindow,
    events: &[CalendarEvent],
    accounts: &[String],
) -> CalendarMatch {
    match call.platform {
        Platform::Slack => return CalendarMatch::Unmatched(NoMatchReason::Huddle),
        Platform::Meet | Platform::Teams | Platform::Zoom | Platform::Other => {}
    }
    if accounts.is_empty() {
        return CalendarMatch::Unmatched(NoMatchReason::NoAccount);
    }
    let mut candidates: Vec<(MatchRank, &CalendarEvent)> = events
        .iter()
        .filter_map(|event| Some((rank(call, event, accounts)?, event)))
        .collect();
    // The event id last, so equal ranks give the same winner on every run.
    candidates.sort_by(|(left, left_event), (right, right_event)| {
        (left.order_key(), &left_event.event_id).cmp(&(right.order_key(), &right_event.event_id))
    });
    let candidate_count = candidates.len();
    let runner_up = candidates.get(1).map(|(rank, _)| *rank);
    let Some((rank, event)) = candidates.into_iter().next() else {
        return CalendarMatch::Unmatched(NoMatchReason::NoOverlappingEvent);
    };
    CalendarMatch::Matched(MatchedEvent {
        observation_id: event.observation_id,
        account: event.account.clone(),
        event_id: event.event_id.clone(),
        title: event.title.clone(),
        invited: event.invited.clone(),
        rank,
        runner_up,
        candidate_count,
    })
}

fn rank(call: &CallWindow, event: &CalendarEvent, accounts: &[String]) -> Option<MatchRank> {
    match event.status {
        EventStatus::Cancelled => return None,
        EventStatus::Confirmed | EventStatus::Tentative => {}
    }
    if event.is_declined_by_account {
        return None;
    }
    // All-day events carry no time and say nothing about a call.
    let (event_start, event_end) = event.timed?;
    let account_rank = accounts
        .iter()
        .position(|account| *account == event.account)?;
    let overlap_s =
        event_end.min(call.ended_at).as_second() - event_start.max(call.started_at).as_second();
    if overlap_s <= 0 {
        return None;
    }
    let is_same_meet_code = call
        .meet_code
        .as_ref()
        .is_some_and(|code| event.meet_codes.contains(code));
    Some(MatchRank {
        is_same_meet_code,
        overlap_s,
        has_meet_link: !event.meet_codes.is_empty(),
        account_rank,
    })
}
