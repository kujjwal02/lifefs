//! The bytes of a file one response carries, from the request's `Range` header. The header is
//! parsed by [`RequestedRange::of_header`], the one parser the server's Drive stream uses too.

use lifefs_media_archive::RequestedRange;

use super::MediaRequestError;

/// The most bytes one response holds. A seek in a long video then never loads the whole file in
/// memory; the webview asks for the next part.
const PART_CAP_BYTES: u64 = 4 * 1024 * 1024;

/// Whether the response carries the bytes or only the headers that describe them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// `HEAD`.
    Headers,
    /// `GET`.
    Body,
}

/// The bytes of the file one response carries. `first` and `last` are inclusive offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    /// A 200 answer: the request had no `Range` this module reads.
    Whole,
    /// A 206 answer.
    Part { first: u64, last: u64 },
}

/// The bytes to send for a `Range` header value on a file of `file_bytes`.
///
/// A header that is not one `bytes=` range (several ranges, another unit, `5-3`, text that is
/// not ASCII) is ignored, as HTTP allows: the request is answered as if it had none. A request
/// with no range gets the whole file only up to [`PART_CAP_BYTES`]; a `GET` of a larger file
/// gets 416 so the player asks for a range, and a `HEAD` gets 200 with the full length.
///
/// A range over the cap is cut to its first [`PART_CAP_BYTES`], a suffix range too. The
/// `Content-Range` states the bytes sent, so the player asks for the rest.
///
/// Known limit: HTTP gives no 416 to a request with no `Range`. The webview's player always
/// sends one, and a 416 is cheaper than a whole video held in memory.
///
/// # Errors
///
/// `RangeNotSatisfiable` when the range starts past the end of the file, or the file is empty.
/// `RangeRequired` for a `GET` with no range on a file over the cap.
pub fn byte_range(
    header: Option<&str>,
    file_bytes: u64,
    reply: Reply,
) -> Result<ByteRange, MediaRequestError> {
    let Some(spec) = header.and_then(RequestedRange::of_header) else {
        return match reply {
            Reply::Headers => Ok(ByteRange::Whole),
            Reply::Body if file_bytes <= PART_CAP_BYTES => Ok(ByteRange::Whole),
            Reply::Body => Err(MediaRequestError::RangeRequired),
        };
    };
    let last_in_file = file_bytes
        .checked_sub(1)
        .ok_or(MediaRequestError::RangeNotSatisfiable)?;
    let (first, last) = match spec {
        RequestedRange::Suffix { suffix_bytes: 0 } => {
            return Err(MediaRequestError::RangeNotSatisfiable);
        }
        RequestedRange::Suffix { suffix_bytes } => {
            (file_bytes.saturating_sub(suffix_bytes), last_in_file)
        }
        RequestedRange::From { first, last } => (
            first,
            last.map_or(last_in_file, |last| last.min(last_in_file)),
        ),
    };
    if first > last_in_file {
        return Err(MediaRequestError::RangeNotSatisfiable);
    }
    Ok(ByteRange::Part {
        first,
        last: last.min(first.saturating_add(PART_CAP_BYTES - 1)),
    })
}
