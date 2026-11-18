//! How the quote check compares text: as words, lower case, punctuation as spaces, fillers
//! gone. Ported from meeting-capture `crates/pipeline/src/extraction/citations.rs`.

use std::collections::HashMap;

use crate::prompt::LineSegment;

// Words that captions add or drop at random, and the model then does the same in its quotes.
const FILLERS: [&str; 10] = [
    "um", "uh", "hmm", "like", "matlab", "haan", "ok", "okay", "yeah", "so",
];

// A merged line holds several segments; the citation's time comes from the one with the quote.
pub(crate) fn best_segment<'a>(
    segments: &'a [LineSegment],
    quote: &[String],
) -> Option<&'a LineSegment> {
    segments
        .iter()
        .find(|segment| holds_phrase(&words(&segment.text), quote))
        .or_else(|| {
            segments.iter().max_by(|left, right| {
                coverage(quote, &words(&left.text)).total_cmp(&coverage(quote, &words(&right.text)))
            })
        })
}

// Whole words in order, so "he s" never matches inside "the sea".
pub(crate) fn holds_phrase(line: &[String], quote: &[String]) -> bool {
    !quote.is_empty() && line.windows(quote.len()).any(|window| window == quote)
}

/// Lower case, punctuation as spaces, fillers gone.
pub(crate) fn words(text: &str) -> Vec<String> {
    let spaced: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| {
            if character.is_alphanumeric() || character == '_' {
                character
            } else {
                ' '
            }
        })
        .collect();
    spaced
        .split_whitespace()
        .filter(|word| !FILLERS.contains(word))
        .map(str::to_owned)
        .collect()
}

/// The share of the quote's words found in `line`, each line word used once.
pub(crate) fn coverage(quote: &[String], line: &[String]) -> f64 {
    let mut unused: HashMap<&str, usize> = HashMap::new();
    for word in line {
        *unused.entry(word.as_str()).or_default() += 1;
    }
    let hits = quote
        .iter()
        .filter(|word| match unused.get_mut(word.as_str()) {
            Some(left) if *left > 0 => {
                *left -= 1;
                true
            }
            _ => false,
        })
        .count();
    #[expect(clippy::cast_precision_loss, reason = "word counts are far below 2^52")]
    let share = hits as f64 / quote.len() as f64;
    share
}
