//! A ranged read of one archived Drive file as a byte stream, for a player that seeks, and the
//! lookup of an archived file's Drive id from the call's manifest.

use std::num::NonZeroUsize;

use futures::{Stream, TryStreamExt as _};
use http_range_header::SyntacticallyCorrectRange;
use lifefs_core::{DriveFileId, MediaFile};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderName, RANGE};

use crate::drive::{DriveClient, Retries, network_error};
use crate::drive_files::{RemoteFile, file_url};
use crate::error::DriveError;
use crate::flac_copy::{flac_name, is_flac_candidate};

/// One byte range a player asked for. Several ranges, another unit and a malformed value are no
/// [`RequestedRange`]: HTTP lets a server ignore such a `Range` and send the whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedRange {
    /// `bytes=<first>-<last>`, or `bytes=<first>-` to the end. `first <= last`.
    From { first: u64, last: Option<u64> },
    /// `bytes=-<suffix_bytes>`: the last bytes of the file.
    Suffix { suffix_bytes: u64 },
}

impl RequestedRange {
    /// The one range of a `Range` header value, parsed by `http-range-header`, the parser
    /// tower-http uses. `None` for a value that is not exactly one `bytes=` range.
    #[must_use]
    pub fn of_header(value: &str) -> Option<Self> {
        let parsed =
            http_range_header::parse_range_header_with_max_ranges(value, NonZeroUsize::MIN).ok()?;
        match parsed.into_ranges().as_slice() {
            [SyntacticallyCorrectRange::FromStart(first)] => Some(Self::From {
                first: *first,
                last: None,
            }),
            [SyntacticallyCorrectRange::Indexed(first, last)] => Some(Self::From {
                first: *first,
                last: Some(*last),
            }),
            [SyntacticallyCorrectRange::FromLast(suffix_bytes)] => Some(Self::Suffix {
                suffix_bytes: *suffix_bytes,
            }),
            _ => None,
        }
    }

    /// The `Range` header value that asks Drive for this range.
    #[must_use]
    pub fn header_value(self) -> String {
        match self {
            Self::From { first, last: None } => format!("bytes={first}-"),
            Self::From {
                first,
                last: Some(last),
            } => format!("bytes={first}-{last}"),
            Self::Suffix { suffix_bytes } => format!("bytes=-{suffix_bytes}"),
        }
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

impl<Root> DriveClient<Root> {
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
        range: Option<RequestedRange>,
    ) -> Result<DriveMedia, DriveError> {
        let url = file_url(id);
        let response = self
            .call_with("the file", Retries::Playback, |http| {
                let request = http.get(&url).query(&[("alt", "media")]);
                match range {
                    Some(range) => request.header(RANGE, range.header_value()),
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
    /// counts. A stem with no such copy has its FLAC there instead, found by the stem's size
    /// and SHA-256 that the archive run wrote beside it, or when no file carries them (another
    /// OAuth client wrote them), by being the one FLAC of the stem's name. A player gets FLAC
    /// bytes for it.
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
        let held = self.children(&parent).await?;
        let original = held
            .iter()
            .find(|held| held.name == name && held.has_content(file.bytes, &file.sha256));
        let copy = original.or_else(|| {
            is_flac_candidate(file)
                .then(|| flac_name(name))
                .and_then(|flac_name| flac_copy_of(&held, file, &flac_name))
        });
        copy.map(|held| held.id.clone()).ok_or_else(missing)
    }
}

/// The FLAC of stem `file` among `held`: the one the archive run stamped with the stem's size
/// and SHA-256, else the only untrashed file of `flac_name`. Drive shows app properties only to
/// the OAuth client that wrote them, so after a client change the name is all there is. Playback
/// proves no copy, so the name is enough; no file or several of that name find nothing.
fn flac_copy_of<'held>(
    held: &'held [RemoteFile],
    file: &MediaFile,
    flac_name: &str,
) -> Option<&'held RemoteFile> {
    let stamped = held
        .iter()
        .find(|held| held.name == flac_name && held.is_flac_of(file.bytes, &file.sha256));
    stamped.or_else(|| {
        let mut named = held
            .iter()
            .filter(|held| held.name == flac_name && !held.is_trashed);
        let only = named.next().filter(|_| named.next().is_none())?;
        tracing::debug!(
            file.name = flac_name,
            "no FLAC carries the stem's app properties; playing the one FLAC of its name"
        );
        Some(only)
    })
}

/// A header value that is visible ASCII; any other value counts as absent.
fn header_text(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}
