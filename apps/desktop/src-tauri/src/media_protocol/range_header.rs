//! The bytes of a file one response carries, from the request's `Range` header.

use super::MediaRequestError;

/// The most bytes one response holds. A seek in a long video then never loads the whole file in
/// memory; the webview asks for the next part.
const PART_CAP_BYTES: u64 = 4 * 1024 * 1024;

/// The bytes of the file one response carries. `first` and `last` are inclusive offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    Whole,
    Part { first: u64, last: u64 },
}

/// The bytes to send for a `Range` header value on a file of `file_bytes`.
///
/// # Errors
///
/// Fails when the header is not one `bytes=a-b`, `bytes=a-` or `bytes=-n` range inside the file.
pub fn byte_range(header: Option<&str>, file_bytes: u64) -> Result<ByteRange, MediaRequestError> {
    let Some(header) = header else {
        // HTTP allows 206 only as the answer to a `Range`; a client that sent none reads the
        // body as the whole file.
        return Ok(ByteRange::Whole);
    };
    let unsatisfiable = MediaRequestError::RangeNotSatisfiable;
    let last_in_file = file_bytes.checked_sub(1).ok_or(unsatisfiable)?;
    let (first_text, last_text) = header
        .trim()
        .strip_prefix("bytes=")
        .and_then(|range| range.split_once('-'))
        .ok_or(unsatisfiable)?;
    let (first, last) = match (offset(first_text)?, offset(last_text)?) {
        (None, None | Some(0)) => return Err(unsatisfiable),
        // `-n` is the last n bytes.
        (None, Some(suffix_bytes)) => (file_bytes.saturating_sub(suffix_bytes), last_in_file),
        (Some(first), None) => (first, last_in_file),
        (Some(first), Some(last)) => (first, last.min(last_in_file)),
    };
    if first > last {
        return Err(unsatisfiable);
    }
    Ok(ByteRange::Part {
        first,
        last: last.min(first.saturating_add(PART_CAP_BYTES - 1)),
    })
}

// One side of a range: absent, or digits only. `u64::from_str` alone would accept a `+` sign,
// and a second range (`0-1,5-6`) fails here on its comma.
fn offset(text: &str) -> Result<Option<u64>, MediaRequestError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(MediaRequestError::RangeNotSatisfiable);
    }
    text.parse()
        .map(Some)
        .map_err(|_| MediaRequestError::RangeNotSatisfiable)
}
