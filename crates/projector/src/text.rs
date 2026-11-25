//! Text helpers shared by the views and the splice.

use sha2::{Digest as _, Sha256};

use crate::splice;

/// Makes what someone said one line of literal Markdown: it cannot open a heading, list, code
/// block, comment, link, embed, tag, math or HTML in the note.
pub(crate) fn inline_markdown(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for (index, word) in text.split_whitespace().enumerate() {
        if index > 0 {
            escaped.push(' ');
        }
        for character in word.chars() {
            // `^` too: a trailing ` ^s12` would be a second block id that citations jump to.
            if "\\`*_[]<>#%$|~=!^".contains(character) {
                escaped.push('\\');
            }
            escaped.push(character);
        }
    }
    escaped
}

/// The owner's own Markdown as they wrote it, or `None` when it is blank. Every `%` in a run of
/// two or more gets a backslash: an unpaired `%%` would open an Obsidian comment that hides the
/// rest of the note, and a line the splice would read as a section marker starts with `%%`, so
/// the owner's text can neither close its own section nor open another one. Indents stay.
pub(crate) fn owner_markdown(markdown: &str) -> Option<String> {
    let markdown = markdown.trim_end();
    if markdown.trim_start().is_empty() {
        return None;
    }
    let characters: Vec<char> = markdown.chars().collect();
    let mut escaped = String::with_capacity(markdown.len());
    for (index, &character) in characters.iter().enumerate() {
        let is_percent =
            |offset: Option<usize>| offset.and_then(|at| characters.get(at)) == Some(&'%');
        if character == '%' && (is_percent(index.checked_sub(1)) || is_percent(Some(index + 1))) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    debug_assert!(
        !escaped.lines().any(|line| {
            let marker = line.trim_start();
            marker.starts_with(splice::BEGIN) || marker.starts_with(splice::END)
        }),
        "owner text kept a section marker"
    );
    Some(escaped)
}

/// `m:ss`, or `h:mm:ss` from one hour on. Whole seconds are enough to find a moment in a call.
pub(crate) fn offset_label(offset_s: f64) -> String {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let total_s = offset_s.max(0.0) as u64;
    let (hours, minutes, seconds) = (total_s / 3600, total_s / 60 % 60, total_s % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// SHA-256 of a note or a section, in lowercase hex.
pub(crate) fn sha256_hex(contents: &[u8]) -> String {
    Sha256::digest(contents)
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect()
}
