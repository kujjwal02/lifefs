//! The one rule for which call owns a call audio line, and the facts of one call key it reads.
//!
//! A line carries its call key and its own time ([`super::said_at`]). One key names many calls
//! (a weekly Meet code, a rejoin), so the rule picks the call from the key's calls and the key's
//! captures:
//!
//! 1. A call whose span holds the line's time owns it. Of two such calls the newest start wins.
//! 2. Else a capture of the key that holds the time, within [`CALL_EDGE_SLACK`], gives the line
//!    to the call that owns the capture: the call its span overlaps most, else the call nearest
//!    its start. A capture runs on the Mac's clock, so a line late after the call's recorded end
//!    or early before its first Meet line still joins the call it was recorded in.
//! 3. Else the call nearest the time within the slack owns it. At equal distance the newest
//!    start wins.
//!
//! A capture counts once both its `capture_started` and `capture_ended` lines are stored. An
//! open capture has no end to bound it, and a key's next call may be a week later.
//!
//! A line's capture, which joins a capture's windows to its closing lines, is the closed capture
//! that holds its time within the slack. When two hold it, a line said at a capture's end takes
//! the capture whose end is nearest, and any other line the capture that started last
//! ([`CaptureMoment`]).

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{Call, CallAudioLine, CallEndReason, CallId, ClosedSet, SourceKind};
use sqlx::PgConnection;

use super::lines::{CaptureMoment, read_body, said_at};
use crate::{Result, clock};

/// How far a line's time may fall outside its call or its capture. The desktop starts and stops
/// capture on the events that also open and end the call, so the times differ by scheduling only.
pub(crate) const CALL_EDGE_SLACK: SignedDuration = SignedDuration::from_secs(30);

/// The sources that open a call. A line's key is a Meet code or a huddle id, and the line does
/// not say which, so the rule reads the calls of both.
pub(crate) const CALL_SOURCES: [SourceKind; 2] = [SourceKind::Meet, SourceKind::SlackHuddle];

/// A stretch of time. `ended_at` is `None` while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) started_at: Timestamp,
    pub(crate) ended_at: Option<Timestamp>,
}

impl Span {
    /// The span of a call that started at `started_at` and is now `call`.
    pub(crate) fn of_call(started_at: Timestamp, call: &Call) -> Self {
        let ended_at = match call {
            Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => None,
            Call::Ended { ended_at, .. } => Some(*ended_at),
        };
        Self {
            started_at,
            ended_at,
        }
    }

    /// How far `at` falls outside the span: zero from its start to its end, or to any later time
    /// while it is open.
    fn distance_to(&self, at: Timestamp) -> SignedDuration {
        let before_start = self.started_at.duration_since(at);
        let after_end = self
            .ended_at
            .map_or(SignedDuration::ZERO, |ended_at| at.duration_since(ended_at));
        before_start.max(after_end).max(SignedDuration::ZERO)
    }

    /// How long the two spans share. Zero or less when they do not meet.
    fn overlap(&self, other: &Self) -> SignedDuration {
        let start = self.started_at.max(other.started_at);
        let end = self.end_or_never().min(other.end_or_never());
        end.duration_since(start)
    }

    fn end_or_never(&self) -> Timestamp {
        self.ended_at.unwrap_or(Timestamp::MAX)
    }

    /// The smallest span that holds both, open when either is open.
    fn hull(&self, other: &Self) -> Self {
        Self {
            started_at: self.started_at.min(other.started_at),
            ended_at: self.ended_at.zip(other.ended_at).map(|(a, b)| a.max(b)),
        }
    }
}

/// A call of one key, as the rule needs it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyedCall {
    pub(crate) id: CallId,
    span: Span,
}

/// Every call and every closed capture of one call key.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyBook {
    calls: Vec<KeyedCall>,
    captures: Vec<Span>,
    /// When the user stopped each call of the key that ended with a Stop. Such an end is final
    /// (decision 55), so a move of another call never changes it.
    user_stops: BTreeMap<CallId, Timestamp>,
}

impl KeyBook {
    /// The call that owns a line said at `at`, by the rule in the module docs. `None` when no
    /// call can own it; the line waits and joins when its call opens.
    pub(crate) fn owner(&self, at: Timestamp) -> Option<&KeyedCall> {
        let holding_call = self
            .calls
            .iter()
            .filter(|call| call.span.distance_to(at) == SignedDuration::ZERO)
            .max_by_key(|call| call.span.started_at);
        holding_call
            .or_else(|| {
                self.capture_at(at, CaptureMoment::Inside)
                    .and_then(|capture| self.capture_owner(capture))
            })
            .or_else(|| self.nearest_call(at))
    }

    /// The book with `call` at `span`, or without it for `None`: the book as it stood before
    /// the call book opened, ended, reopened or settled that one call.
    pub(crate) fn with_call_span(&self, call: CallId, span: Option<Span>) -> Self {
        let mut calls: Vec<KeyedCall> = self
            .calls
            .iter()
            .copied()
            .filter(|keyed| keyed.id != call)
            .collect();
        calls.extend(span.map(|span| KeyedCall { id: call, span }));
        Self {
            calls,
            captures: self.captures.clone(),
            user_stops: self.user_stops.clone(),
        }
    }

    /// Whether audio said at `at` came after the user stopped the call that recorded it: the
    /// key's call that started last at or before `at` ended with a Stop before `at`. A word said
    /// at the Stop's own time counts as before it, as a Meet or huddle line does. A
    /// call that opens after the Stop, such as a resume, records again from its start.
    pub(crate) fn is_after_user_stop(&self, at: Timestamp) -> bool {
        self.calls
            .iter()
            .filter(|call| call.span.started_at <= at)
            .max_by_key(|call| call.span.started_at)
            .and_then(|call| self.user_stops.get(&call.id))
            .is_some_and(|stopped_at| *stopped_at < at)
    }

    pub(crate) fn owning_call(&self, at: Timestamp) -> Option<CallId> {
        self.owner(at).map(|call| call.id)
    }

    /// The times a line of `call` can have: the call's span and the spans of the captures it
    /// owns, widened by the slack. A read uses it to skip the key's other lines before parsing.
    pub(crate) fn line_times_of(&self, call: CallId) -> Option<Span> {
        let owned = self.calls.iter().find(|keyed| keyed.id == call)?;
        let hull = self
            .captures
            .iter()
            .filter(|capture| self.capture_owner(capture).map(|owner| owner.id) == Some(call))
            .fold(owned.span, |hull, capture| hull.hull(capture));
        Some(Span {
            started_at: hull.started_at.saturating_sub(CALL_EDGE_SLACK).ok()?,
            ended_at: hull
                .ended_at
                .and_then(|ended_at| ended_at.saturating_add(CALL_EDGE_SLACK).ok()),
        })
    }

    /// When the closed capture that holds a line said at `at`, within the slack, started. The
    /// capture a window or a closing line belongs to. When two captures hold `at`, `moment`
    /// breaks the tie: a line said at a capture's end goes to the capture whose end is nearest.
    /// `None` when no closed capture is that near.
    pub(crate) fn capture_started_near(
        &self,
        at: Timestamp,
        moment: CaptureMoment,
    ) -> Option<Timestamp> {
        self.capture_at(at, moment)
            .map(|capture| capture.started_at)
    }

    fn capture_at(&self, at: Timestamp, moment: CaptureMoment) -> Option<&Span> {
        let end_gap = |capture: &Span| match moment {
            CaptureMoment::Inside => SignedDuration::ZERO,
            CaptureMoment::End => capture.ended_at.map_or(SignedDuration::MAX, |ended_at| {
                at.duration_since(ended_at).abs()
            }),
        };
        self.captures
            .iter()
            .map(|capture| (capture.distance_to(at), capture))
            .filter(|(distance, _)| *distance <= CALL_EDGE_SLACK)
            .min_by_key(|(distance, capture)| {
                (*distance, end_gap(capture), Reverse(capture.started_at))
            })
            .map(|(_, capture)| capture)
    }

    fn capture_owner(&self, capture: &Span) -> Option<&KeyedCall> {
        self.calls
            .iter()
            .map(|call| (call.span.overlap(capture), call))
            .filter(|(overlap, _)| *overlap > SignedDuration::ZERO)
            .max_by_key(|(overlap, call)| (*overlap, call.span.started_at))
            .map(|(_, call)| call)
            .or_else(|| self.nearest_call(capture.started_at))
    }

    fn nearest_call(&self, at: Timestamp) -> Option<&KeyedCall> {
        self.calls
            .iter()
            .map(|call| (call.span.distance_to(at), call))
            .filter(|(distance, _)| *distance <= CALL_EDGE_SLACK)
            .min_by_key(|(distance, call)| (*distance, Reverse(call.span.started_at)))
            .map(|(_, call)| call)
    }
}

/// Reads the calls and the closed captures of `key`.
///
/// # Errors
/// [`Error::Corrupt`] for a stored call or line that does not parse, or [`Error::Database`].
pub(crate) async fn key_book(connection: &mut PgConnection, key: &str) -> Result<KeyBook> {
    let (calls, user_stops) = calls_of_key(connection, key).await?;
    Ok(KeyBook {
        calls,
        captures: captures_of_key(connection, key).await?,
        user_stops,
    })
}

async fn calls_of_key(
    connection: &mut PgConnection,
    key: &str,
) -> Result<(Vec<KeyedCall>, BTreeMap<CallId, Timestamp>)> {
    let call_sources: Vec<&str> = CALL_SOURCES.map(SourceKind::as_str).to_vec();
    // Naming the source kinds lets the `calls_by_key` index serve the query.
    let rows = sqlx::query!(
        "SELECT id, started_at, call FROM calls
         WHERE source_kind = ANY($1) AND meeting_key = $2",
        // The macro expects `&[String]` for a text array; `&[&str]` encodes the same array.
        &call_sources as &[&str],
        key,
    )
    .fetch_all(connection)
    .await?;
    let mut calls = Vec::with_capacity(rows.len());
    let mut user_stops = BTreeMap::new();
    for row in rows {
        let call: Call = serde_json::from_value(row.call)?;
        let id = CallId::from_uuid(row.id);
        if let Call::Ended {
            reason: CallEndReason::UserStopped,
            ended_at,
        } = call
        {
            user_stops.insert(id, ended_at);
        }
        calls.push(KeyedCall {
            id,
            span: Span::of_call(clock::from_db(row.started_at, "started_at")?, &call),
        });
    }
    Ok((calls, user_stops))
}

/// The key's captures, each `capture_ended` paired with the latest unpaired `capture_started`
/// at or before it. A start with no end is open and left out.
async fn captures_of_key(connection: &mut PgConnection, key: &str) -> Result<Vec<Span>> {
    let bodies = sqlx::query_scalar!(
        "SELECT raw FROM observations
         WHERE source_id = $1 AND stream_key = $2
           AND body ->> 'type' IN ('capture_started', 'capture_ended')",
        SourceKind::CallAudio.as_str(),
        key,
    )
    .fetch_all(connection)
    .await?;
    let mut edges = Vec::with_capacity(bodies.len());
    for raw in &bodies {
        let line = read_body(raw)?;
        let edge = match line {
            CallAudioLine::CaptureStarted { .. } => CaptureEdge::Started,
            CallAudioLine::CaptureEnded { .. } => CaptureEdge::Ended,
            CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::TranscriptsComplete { .. }
            | CallAudioLine::LanguageCheckComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. } => continue,
        };
        edges.push((said_at(&line), edge));
    }
    Ok(paired_captures(edges))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CaptureEdge {
    Started,
    Ended,
}

fn paired_captures(mut edges: Vec<(Timestamp, CaptureEdge)>) -> Vec<Span> {
    // At one instant a start sorts before an end, so a zero-length capture still pairs.
    edges.sort_unstable();
    let mut open_starts: Vec<Timestamp> = Vec::new();
    let mut captures = Vec::new();
    for (at, edge) in edges {
        match edge {
            CaptureEdge::Started => open_starts.push(at),
            CaptureEdge::Ended => {
                if let Some(started_at) = open_starts.pop() {
                    captures.push(Span {
                        started_at,
                        ended_at: Some(at),
                    });
                }
            }
        }
    }
    captures
}
