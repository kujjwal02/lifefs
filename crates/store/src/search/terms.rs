//! Query parsing and snippets, lifted from mrec `crates/store/src/search.rs`.
//!
//! No user-supplied operator survives parsing. Each term keeps only letters, digits and spaces,
//! is quoted, and is joined with `&`; a trailing `*` becomes a prefix match. Quotes inside a
//! phrase cannot become tsquery syntax.

use crate::{Error, Result};

const MAX_QUERY_BYTES: usize = 4096;
const MAX_TERMS: usize = 64;
/// The snippet shows this many characters, starting a little before the first hit.
const SNIPPET_CHARS: usize = 200;
const SNIPPET_LEAD_CHARS: usize = 60;
/// `ts_headline` wraps each hit in these. Neither can occur in parsed terms.
const HIT_START: char = '\u{1}';
const HIT_END: char = '\u{2}';

/// The `ts_headline` options that wrap each hit in [`HIT_START`] and [`HIT_END`].
pub(crate) fn headline_options() -> String {
    format!("StartSel=\"{HIT_START}\", StopSel=\"{HIT_END}\", HighlightAll=true")
}

/// The `to_tsquery('simple', ...)` text for `input`, or `None` when it holds no term.
pub(crate) fn tsquery(input: &str) -> Result<Option<String>> {
    if input.len() > MAX_QUERY_BYTES {
        return Err(Error::Invalid {
            field: "search text",
            reason: "longer than 4096 bytes",
        });
    }
    let mut characters = input.chars().peekable();
    let mut terms = Vec::new();
    while let Some(character) = characters.next() {
        let mut term = String::new();
        if character == '"' {
            for next in characters.by_ref() {
                if next == '"' {
                    break;
                }
                term.push(if next.is_alphanumeric() { next } else { ' ' });
            }
        } else if character.is_alphanumeric() {
            term.push(character);
            while let Some(next) = characters.next_if(|next| next.is_alphanumeric()) {
                term.push(next);
            }
        } else {
            continue;
        }
        let is_prefix = characters.next_if_eq(&'*').is_some();
        let term = term.split_whitespace().collect::<Vec<_>>().join(" ");
        if !term.is_empty() {
            terms.push(format!("'{term}'{}", if is_prefix { ":*" } else { "" }));
        }
        if terms.len() > MAX_TERMS {
            return Err(Error::Invalid {
                field: "search text",
                reason: "more than 64 terms",
            });
        }
    }
    Ok((!terms.is_empty()).then(|| terms.join(" & ")))
}

/// Strips the hit markers from `marked`, crops it to [`SNIPPET_CHARS`] around the first hit,
/// and returns the hits as Unicode scalar offsets into the snippet (not UTF-8 bytes or UTF-16
/// units), as mrec's clients expect.
pub(crate) fn snippet(marked: &str) -> (String, Vec<[u32; 2]>) {
    let mut clean = Vec::new();
    let mut hits = Vec::new();
    let mut hit_start = None;
    for character in marked.chars() {
        match character {
            HIT_START => hit_start = Some(clean.len()),
            HIT_END => {
                if let Some(start) = hit_start.take() {
                    hits.push((start, clean.len()));
                }
            }
            _ => clean.push(character),
        }
    }
    let begin = hits
        .first()
        .map_or(0, |(start, _)| start.saturating_sub(SNIPPET_LEAD_CHARS));
    let end = begin.saturating_add(SNIPPET_CHARS).min(clean.len());
    let offsets = hits
        .into_iter()
        .filter_map(|(start, stop)| {
            let start = start.max(begin);
            let stop = stop.min(end);
            (start < stop).then(|| [offset(start - begin), offset(stop - begin)])
        })
        .collect();
    let text = clean.get(begin..end).unwrap_or_default().iter().collect();
    (text, offsets)
}

fn offset(chars: usize) -> u32 {
    u32::try_from(chars).unwrap_or(u32::MAX)
}
