//! Text helpers shared by the views and the splice.

use sha2::{Digest as _, Sha256};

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
