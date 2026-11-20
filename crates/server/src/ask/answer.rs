//! Checks an answer's citation marks against the store before any answer text is sent or
//! stored. A mark that is malformed, names no stored line, or cannot be checked is removed.

use std::collections::{HashMap, HashSet};

use lifefs_core::MeetingId;

use super::citations::{Citation, Mark, find_marks};
use crate::library_port::MeetingLibrary;

/// Distinct citations checked per answer, in one store query. Later distinct marks are removed
/// unchecked, so a long answer cannot make the query unbounded.
const MAX_CHECKED_CITATIONS: usize = 32;

/// An answer whose every citation mark names a stored transcript line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedAnswer {
    pub text: String,
    /// Each cited line once, in order of first use.
    pub citations: Vec<Citation>,
    pub dropped_citation_count: u32,
}

/// Removes each mark that is malformed or names a line the store does not have. A store error
/// on one check removes that mark only, so the answer is still sent.
pub async fn check_citations(library: &dyn MeetingLibrary, answer: &str) -> CheckedAnswer {
    let spans = find_marks(answer);
    let stored = stored_citations(library, spans.iter().map(|span| span.mark)).await;
    let mut checked = CheckedAnswer {
        text: String::with_capacity(answer.len()),
        citations: Vec::new(),
        dropped_citation_count: 0,
    };
    let mut listed = HashSet::new();
    let mut cursor = 0_usize;
    for span in spans {
        checked
            .text
            .push_str(answer.get(cursor..span.bytes.start).unwrap_or_default());
        cursor = span.bytes.end;
        let kept = match span.mark {
            Mark::Malformed => None,
            Mark::Cited(citation) => stored
                .get(&citation)
                .copied()
                .unwrap_or(false)
                .then_some(citation),
        };
        if let Some(citation) = kept {
            checked
                .text
                .push_str(answer.get(span.bytes).unwrap_or_default());
            if listed.insert(citation) {
                checked.citations.push(citation);
            }
        } else {
            checked.dropped_citation_count = checked.dropped_citation_count.saturating_add(1);
            drop_space_before(&mut checked.text, answer.get(cursor..).unwrap_or_default());
        }
    }
    checked
        .text
        .push_str(answer.get(cursor..).unwrap_or_default());
    checked
}

/// Whether each distinct citation names a stored line, all checked in one store query.
async fn stored_citations(
    library: &dyn MeetingLibrary,
    marks: impl Iterator<Item = Mark>,
) -> HashMap<Citation, bool> {
    let mut distinct: Vec<Citation> = Vec::new();
    for mark in marks {
        match mark {
            Mark::Cited(citation) if !distinct.contains(&citation) => distinct.push(citation),
            Mark::Cited(_) | Mark::Malformed => {}
        }
    }
    distinct.truncate(MAX_CHECKED_CITATIONS);
    // A seq outside u32 names no stored line, so it is left out of the query.
    let lines: Vec<(MeetingId, u32)> = distinct
        .iter()
        .filter_map(|citation| {
            Some((
                MeetingId::from_uuid(citation.meeting_id),
                stored_seq(citation)?,
            ))
        })
        .collect();
    let found = match library.stored_transcript_lines(&lines).await {
        Ok(found) => found,
        Err(error) => {
            log_check_failed(error.kind());
            HashSet::new()
        }
    };
    distinct
        .into_iter()
        .map(|citation| {
            let is_stored = stored_seq(&citation).is_some_and(|seq| {
                found.contains(&(MeetingId::from_uuid(citation.meeting_id), seq))
            });
            (citation, is_stored)
        })
        .collect()
}

fn stored_seq(citation: &Citation) -> Option<u32> {
    u32::try_from(citation.seq).ok()
}

/// A removed mark leaves no doubled or dangling space: "claim [mark]." reads "claim.".
fn drop_space_before(text: &mut String, after: &str) {
    let is_closing = after
        .chars()
        .next()
        .is_none_or(|next| next.is_whitespace() || matches!(next, '.' | ',' | ';' | ':' | ')'));
    if is_closing && text.ends_with(' ') {
        text.pop();
    }
}

fn log_check_failed(kind: &'static str) {
    tracing::warn!(
        error.kind = kind,
        "citation check failed; the mark is removed"
    );
}
