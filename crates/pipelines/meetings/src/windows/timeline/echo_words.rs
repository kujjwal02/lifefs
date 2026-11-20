//! The mic's words that are the remote speakers heard through the user's speakers.

use lifefs_core::Stem;

use super::{SpeechLine, joined};
use crate::windows::SpokenWord;

/// A mic word within this many seconds of the same remote word is that word heard again.
const MAX_ECHO_OFFSET_S: f64 = 0.4;

/// Removes the mic's words that a remote speaker said at the same moment, heard again through
/// the user's speakers. A lone match among the user's own words stays: it is more likely the
/// user saying the same common word. Returns how many words went.
pub(super) fn drop_echo(lines: &mut Vec<SpeechLine>) -> usize {
    let mut remote: Vec<(f64, String)> = lines
        .iter()
        .filter(|line| line.stem == Stem::Remote)
        .flat_map(|line| &line.words)
        .map(|word| (centre_s(word), normalised(&word.text)))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    remote.sort_by(|first, second| first.0.total_cmp(&second.0));
    let is_heard = |word: &SpokenWord| {
        let centre = centre_s(word);
        let text = normalised(&word.text);
        let first = remote.partition_point(|(other_s, _)| *other_s < centre - MAX_ECHO_OFFSET_S);
        remote
            .iter()
            .skip(first)
            .take_while(|(other_s, _)| *other_s <= centre + MAX_ECHO_OFFSET_S)
            .any(|(_, other)| *other == text)
    };
    let mut dropped = 0;
    for line in lines.iter_mut().filter(|line| line.stem == Stem::Local) {
        let words = &line.words;
        let heard: Vec<bool> = words.iter().map(is_heard).collect();
        // A word at either end of the line has no neighbour on that side.
        let is_heard_at = |index: Option<usize>| {
            index
                .and_then(|index| heard.get(index))
                .copied()
                .unwrap_or(false)
        };
        let is_echo: Vec<bool> = (0..words.len())
            .map(|index| {
                is_heard_at(Some(index))
                    && (words.len() == 1
                        || is_heard_at(index.checked_sub(1))
                        || is_heard_at(index.checked_add(1)))
            })
            .collect();
        let echo_count = is_echo.iter().filter(|is_echo| **is_echo).count();
        if echo_count == 0 {
            continue;
        }
        dropped += echo_count;
        let kept: Vec<SpokenWord> = words
            .iter()
            .zip(&is_echo)
            .filter(|(_, is_echo)| !**is_echo)
            .map(|(word, _)| word.clone())
            .collect();
        if let (Some(first), Some(last)) = (kept.first(), kept.last()) {
            line.start_s = first.start_s;
            line.end_s = last.end_s;
        }
        line.words = kept;
    }
    lines.retain(|line| !joined(&line.words).trim().is_empty());
    dropped
}

fn centre_s(word: &SpokenWord) -> f64 {
    f64::midpoint(word.start_s, word.end_s)
}

fn normalised(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
