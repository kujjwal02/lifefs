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

use std::cmp::Reverse;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{Call, CallAudioLine, CallId, ClosedSet, SourceKind};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use super::lines::{read_body, said_at};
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
                self.capture_at(at)
                    .and_then(|capture| self.capture_owner(capture))
            })
            .or_else(|| self.nearest_call(at))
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

    /// The calls a closed capture with an edge at `at` can move lines between: every call of the
    /// key within the slack of the capture, its owner among them. Empty when no closed capture
    /// starts or ends at `at`, so the edge changed no line's call.
    pub(crate) fn calls_near_capture_edge(&self, at: Timestamp) -> Vec<CallId> {
        let Some(capture) = self
            .captures
            .iter()
            .find(|capture| capture.started_at == at || capture.ended_at == Some(at))
        else {
            return Vec::new();
        };
        self.calls
            .iter()
            .filter(|call| call.span.overlap(capture) >= -CALL_EDGE_SLACK)
            .map(|call| call.id)
            .collect()
    }

    fn capture_at(&self, at: Timestamp) -> Option<&Span> {
        self.captures
            .iter()
            .map(|capture| (capture.distance_to(at), capture))
            .filter(|(distance, _)| *distance <= CALL_EDGE_SLACK)
            .min_by_key(|(distance, capture)| (*distance, Reverse(capture.started_at)))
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
    Ok(KeyBook {
        calls: calls_of_key(connection, key).await?,
        captures: captures_of_key(connection, key).await?,
    })
}

async fn calls_of_key(connection: &mut PgConnection, key: &str) -> Result<Vec<KeyedCall>> {
    let call_sources: Vec<&str> = CALL_SOURCES.map(SourceKind::as_str).to_vec();
    // Naming the source kinds lets the `calls_by_key` index serve the query.
    let rows = sqlx::query(
        "SELECT id, started_at, call FROM calls
         WHERE source_kind = ANY($1) AND meeting_key = $2",
    )
    .bind(call_sources)
    .bind(key)
    .fetch_all(connection)
    .await?;
    rows.iter()
        .map(|row| {
            let started_at: OffsetDateTime = row.try_get("started_at")?;
            let ended_at = match serde_json::from_value::<Call>(row.try_get("call")?)? {
                Call::Detected { .. } | Call::Recording { .. } | Call::Paused { .. } => None,
                Call::Ended { ended_at, .. } => Some(ended_at),
            };
            Ok(KeyedCall {
                id: CallId::from_uuid(row.try_get("id")?),
                span: Span {
                    started_at: clock::from_db(started_at, "started_at")?,
                    ended_at,
                },
            })
        })
        .collect()
}

/// The key's captures, each `capture_ended` paired with the latest unpaired `capture_started`
/// at or before it. A start with no end is open and left out.
async fn captures_of_key(connection: &mut PgConnection, key: &str) -> Result<Vec<Span>> {
    let bodies: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT raw FROM observations
         WHERE source_id = $1 AND stream_key = $2
           AND body ->> 'type' IN ('capture_started', 'capture_ended')",
    )
    .bind(SourceKind::CallAudio.as_str())
    .bind(key)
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
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. } => continue,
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
