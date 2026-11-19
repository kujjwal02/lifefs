//! Finds `[meeting:<uuid>:seq:N]` marks in an answer. Pure: the store check is in
//! [`super::turn`].

use std::ops::Range;

use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

const MARK_START: &str = "[meeting:";
const SEQ_SEPARATOR: &str = ":seq:";

/// One transcript line an answer points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Citation {
    pub meeting_id: Uuid,
    pub seq: i64,
}

/// What a mark in the answer text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Cited(Citation),
    /// It starts like a citation but has no UUID or no seq. It is never sent.
    Malformed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkSpan {
    /// Byte range of the whole mark, brackets included.
    pub bytes: Range<usize>,
    pub mark: Mark,
}

/// Every mark in `text`, in order, without overlap.
#[must_use]
pub fn find_marks(text: &str) -> Vec<MarkSpan> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    while let Some(span) = next_mark(text, cursor) {
        cursor = span.bytes.end;
        spans.push(span);
    }
    spans
}

fn next_mark(text: &str, from: usize) -> Option<MarkSpan> {
    let start = from + text.get(from..)?.find(MARK_START)?;
    let inner_start = start + MARK_START.len();
    let rest = text.get(inner_start..)?;
    // An unclosed mark runs to the end of the text, so no half mark is sent.
    let (inner, end) = match rest.find(']') {
        Some(close) => (rest.get(..close)?, inner_start + close + 1),
        None => (rest, text.len()),
    };
    Some(MarkSpan {
        bytes: start..end,
        mark: parse_inner(inner).map_or(Mark::Malformed, Mark::Cited),
    })
}

fn parse_inner(inner: &str) -> Option<Citation> {
    let (meeting, seq) = inner.split_once(SEQ_SEPARATOR)?;
    Some(Citation {
        meeting_id: Uuid::parse_str(meeting).ok()?,
        seq: i64::from(seq.parse::<u32>().ok()?),
    })
}
