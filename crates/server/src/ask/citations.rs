//! Finds `[meeting:<uuid>:seq:N]` marks in an answer. Pure: the store check is in
//! [`super::answer`].

use std::ops::Range;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

const MARK_START: &str = "[meeting:";
const SEQ_SEPARATOR: &str = ":seq:";
/// The longest mark the grammar allows is 61 bytes: the prefix, a hyphenated UUID, the
/// separator, ten digits and `]`. Text that does not close within this many bytes is no mark.
const MAX_MARK_BYTES: usize = 64;
const HYPHENATED_UUID_LEN: usize = 36;

/// One transcript line an answer points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct Citation {
    pub meeting_id: Uuid,
    pub seq: i64,
}

/// What a mark in the answer text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Cited(Citation),
    /// Bracketed like a citation but with no valid UUID or seq inside. It is never sent.
    Malformed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkSpan {
    /// Byte range of the whole mark, brackets included.
    pub bytes: Range<usize>,
    pub mark: Mark,
}

/// Every mark in `text`, in order, without overlap. `[meeting:` with no `]` within
/// [`MAX_MARK_BYTES`] stays answer text.
#[must_use]
pub fn find_marks(text: &str) -> Vec<MarkSpan> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    while let Some(start) = text
        .get(cursor..)
        .and_then(|rest| rest.find(MARK_START))
        .map(|offset| cursor + offset)
    {
        match closed_mark(text, start) {
            Some(span) => {
                cursor = span.bytes.end;
                spans.push(span);
            }
            None => cursor = start + MARK_START.len(),
        }
    }
    spans
}

fn closed_mark(text: &str, start: usize) -> Option<MarkSpan> {
    let inner_start = start + MARK_START.len();
    let window_end = text.len().min(start + MAX_MARK_BYTES);
    // The window can end inside a character; only its bytes up to `]` matter.
    let window = text.as_bytes().get(inner_start..window_end)?;
    let close = window.iter().position(|byte| *byte == b']')?;
    let inner = text.get(inner_start..inner_start + close)?;
    Some(MarkSpan {
        bytes: start..inner_start + close + 1,
        mark: parse_inner(inner).map_or(Mark::Malformed, Mark::Cited),
    })
}

fn parse_inner(inner: &str) -> Option<Citation> {
    let (meeting, seq) = inner.split_once(SEQ_SEPARATOR)?;
    // Only the hyphenated form, which is the form every tool returns.
    if meeting.len() != HYPHENATED_UUID_LEN || !seq.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(Citation {
        meeting_id: Uuid::try_parse(meeting).ok()?,
        seq: i64::from(seq.parse::<u32>().ok()?),
    })
}
