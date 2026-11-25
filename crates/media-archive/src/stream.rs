//! A ranged read of one archived Drive file as a byte stream, for a player that seeks, and the
//! lookup of an archived file's Drive id from the call's manifest.

use futures::{Stream, TryStreamExt as _};
use lifefs_core::{DriveFileId, MediaFile};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderName, RANGE};

use crate::drive::{DriveClient, network_error};
use crate::drive_files::file_url;
use crate::error::DriveError;

/// A longer `Range` value is no single range a browser sends.
const MAX_RANGE_CHARS: usize = 64;
const RANGE_UNIT_PREFIX: &str = "bytes=";

/// One byte range of a browser's `Range` header, `bytes=<start>-[<end>]`, in the form Drive
/// takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteRange(String);

impl ByteRange {
    /// Accepts a single range `bytes=<start>-` or `bytes=<start>-<end>` with `start <= end`.
    ///
    /// # Errors
    /// [`DriveError::Other`] naming the `Range` header and its valid form, for any other value.
    pub fn parse(raw: &str) -> Result<Self, DriveError> {
        let invalid = || DriveError::Other {
            message: format!(
                "the Range header must be one range of the form bytes=<start>-[<end>], at most \
                 {MAX_RANGE_CHARS} characters, with start <= end"
            ),
        };
        if raw.len() > MAX_RANGE_CHARS {
            return Err(invalid());
        }
        let (start, end) = raw
            .strip_prefix(RANGE_UNIT_PREFIX)
            .and_then(|bounds| bounds.split_once('-'))
            .ok_or_else(invalid)?;
        let start_byte = byte_offset(start).ok_or_else(invalid)?;
        if end.is_empty() {
            return Ok(Self(format!("{RANGE_UNIT_PREFIX}{start_byte}-")));
        }
        let end_byte = byte_offset(end).ok_or_else(invalid)?;
        if start_byte > end_byte {
            return Err(invalid());
        }
        Ok(Self(format!("{RANGE_UNIT_PREFIX}{start_byte}-{end_byte}")))
    }

    /// The header value, rebuilt from the parsed offsets.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Digits only: `u64::from_str` alone also takes a leading `+`.
fn byte_offset(digits: &str) -> Option<u64> {
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// How much of the file a [`DriveMedia`] reply carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaExtent {
    /// Drive sent the whole file (200).
    Whole,
    /// Drive sent one range (206); `content_range` is Drive's `Content-Range` value.
    Partial { content_range: String },
}

/// Drive's reply to a media read, before its body is read. The body streams through
/// [`DriveMedia::into_bytes`]; it is never held whole in memory.
#[derive(Debug)]
pub struct DriveMedia {
    extent: MediaExtent,
    content_length_bytes: Option<u64>,
    content_type: Option<String>,
    response: reqwest::Response,
}

impl DriveMedia {
    #[must_use]
    pub const fn extent(&self) -> &MediaExtent {
        &self.extent
    }

    /// The body's length as Drive declared it; `None` when Drive sent no valid `Content-Length`.
    #[must_use]
    pub const fn content_length_bytes(&self) -> Option<u64> {
        self.content_length_bytes
    }

    #[must_use]
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// The body in the blocks Drive sends. A fault mid-body is a [`DriveError::Network`]; the
    /// client's read timeout ends a stalled body.
    pub fn into_bytes(self) -> impl Stream<Item = Result<bytes::Bytes, DriveError>> + Send {
        self.response.bytes_stream().map_err(network_error)
    }
}

impl DriveClient {
    /// Opens Drive file `id` for reading, the whole file or `range` of it. No total timeout: a
    /// player may read a long video for as long as it plays.
    ///
    /// # Errors
    /// [`DriveError::RangeNotSatisfiable`] when `range` starts past the end,
    /// [`DriveError::MalformedReply`] when a 206 has no readable `Content-Range`, and the other
    /// [`DriveError`]s of a Drive request.
    pub async fn media(
        &self,
        id: &DriveFileId,
        range: Option<&ByteRange>,
    ) -> Result<DriveMedia, DriveError> {
        let url = file_url(id);
        let response = self
            .call("the file", |http| {
                let request = http.get(&url).query(&[("alt", "media")]);
                match range {
                    Some(range) => request.header(RANGE, range.as_str()),
                    None => request,
                }
            })
            .await?;
        let headers = response.headers();
        let extent = match response.status() {
            StatusCode::OK => MediaExtent::Whole,
            StatusCode::PARTIAL_CONTENT => MediaExtent::Partial {
                content_range: header_text(headers, &CONTENT_RANGE).ok_or(
                    DriveError::MalformedReply {
                        field: "Content-Range",
                    },
                )?,
            },
            status => {
                return Err(DriveError::Other {
                    message: format!("Drive answered {status} to a media read"),
                });
            }
        };
        let content_length_bytes =
            header_text(headers, &CONTENT_LENGTH).and_then(|length| byte_offset(&length));
        let content_type = header_text(headers, &CONTENT_TYPE);
        Ok(DriveMedia {
            extent,
            content_length_bytes,
            content_type,
            response,
        })
    }

    /// The Drive id of manifest file `file` inside the call's archive folder `call_folder`.
    /// The archive puts each folder part of the relative path in a Drive folder of that name,
    /// and the file under its own name; only a copy with the manifest's size and SHA-256
    /// counts.
    ///
    /// # Errors
    /// [`DriveError::NotFound`] when no folder or file on the path holds the manifest's
    /// content, and the other [`DriveError`]s of a Drive request.
    pub async fn archived_file(
        &self,
        call_folder: &DriveFileId,
        file: &MediaFile,
    ) -> Result<DriveFileId, DriveError> {
        let missing = || DriveError::NotFound {
            what: "the archived file",
        };
        let (folder_names, name) = file.relative_path.parts();
        let mut parent = call_folder.clone();
        for folder_name in folder_names {
            parent = self
                .folder(folder_name, &parent)
                .await?
                .ok_or_else(missing)?;
        }
        self.children(&parent)
            .await?
            .into_iter()
            .find(|held| held.name == name && held.has_content(file.bytes, &file.sha256))
            .map(|held| held.id)
            .ok_or_else(missing)
    }
}

/// A header value that is visible ASCII; any other value counts as absent.
fn header_text(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}
