//! The `lifefs-media` URI scheme: the webview's player reads call media through it, one byte
//! range at a time. A request names a call folder and a path inside it; nothing outside the call
//! media folder is ever read, and nothing is written or deleted here.

mod media_file;
mod range_header;

use std::io::{Read as _, Seek as _, SeekFrom};

use tauri::http::header::{
    ACCEPT_RANGES, ALLOW, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ORIGIN, RANGE,
};
use tauri::http::{HeaderValue, Method, Request, Response, StatusCode};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;
use crate::call_folder_file::CallFolderFile;
use media_file::{MediaKind, RequestedFile};
use range_header::{ByteRange, Reply, byte_range};

/// The scheme name the frontend passes to `convertFileSrc`.
const SCHEME: &str = "lifefs-media";

/// Why a media request got no bytes. The message never holds the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MediaRequestError {
    #[error("the request did not come from the main window")]
    WindowNotAllowed,
    #[error("the request method is not GET or HEAD")]
    MethodNotAllowed,
    #[error("the request path is not <call folder>/<relative path> in plain components")]
    BadPath,
    #[error("the file type is not one of mp4, m4a, wav, webm, mov, ogg, opus, flac, mp3")]
    TypeNotAllowed,
    #[error("a component of the path is a symlink")]
    SymlinkInPath,
    #[error("no regular file is at the path")]
    NotFound,
    #[error("the Range header starts past the end of the file")]
    RangeNotSatisfiable,
    #[error("a GET of a file over the part cap needs a Range header")]
    RangeRequired,
    #[error("the file could not be read")]
    ReadFailed,
    #[error("the app's state is not set up yet")]
    AppNotReady,
}

impl MediaRequestError {
    fn status(self) -> StatusCode {
        match self {
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::BadPath => StatusCode::BAD_REQUEST,
            Self::WindowNotAllowed | Self::TypeNotAllowed => StatusCode::FORBIDDEN,
            // One status for both, so a page cannot tell a symlink from a missing file.
            Self::SymlinkInPath | Self::NotFound => StatusCode::NOT_FOUND,
            Self::RangeNotSatisfiable | Self::RangeRequired => StatusCode::RANGE_NOT_SATISFIABLE,
            Self::ReadFailed => StatusCode::INTERNAL_SERVER_ERROR,
            Self::AppNotReady => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    /// The fixed `error.kind` of the refusal, or `None` for an outcome a player causes in normal
    /// use and that needs no log line.
    fn log_kind(self) -> Option<&'static str> {
        match self {
            Self::MethodNotAllowed | Self::BadPath | Self::TypeNotAllowed => {
                Some("media_protocol.refused")
            }
            Self::WindowNotAllowed => Some("media_protocol.window_not_allowed"),
            Self::SymlinkInPath => Some("media_protocol.symlink_in_path"),
            Self::ReadFailed => Some("media_protocol.read_failed"),
            Self::AppNotReady => Some("media_protocol.app_not_ready"),
            Self::NotFound | Self::RangeNotSatisfiable | Self::RangeRequired => None,
        }
    }
}

/// A refused request, with the file's length when it is known, for the 416 `Content-Range`.
struct Refusal {
    error: MediaRequestError,
    file_bytes: Option<u64>,
}

impl From<MediaRequestError> for Refusal {
    fn from(error: MediaRequestError) -> Self {
        Self {
            error,
            file_bytes: None,
        }
    }
}

/// The bytes one answer carries and the length of the file they come from.
struct Sent {
    range: ByteRange,
    content_bytes: u64,
    file_bytes: u64,
    body: Vec<u8>,
}

/// Adds the `lifefs-media` scheme to the app.
#[must_use]
pub fn register(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder.register_asynchronous_uri_scheme_protocol(SCHEME, |context, request, responder| {
        // Only the main window has a player. The tray, Settings and the inspector get no media.
        if context.webview_label() != crate::windows::MAIN {
            refuse_window(
                responder,
                "a media request came from a window with no player",
            );
            return;
        }
        let app = context.app_handle().clone();
        // The label belongs to the webview, not to the page in it. A page from another origin in
        // the main webview gets no media. A media element sends no `Origin`; the main window's
        // navigation guard keeps such a page out.
        if let Some(origin) = request.headers().get(ORIGIN) {
            let is_app_page = origin
                .to_str()
                .ok()
                .and_then(|origin| url::Url::parse(origin).ok())
                .is_some_and(|origin| crate::windows::is_app_origin(&app, &origin));
            if !is_app_page {
                refuse_window(
                    responder,
                    "a media request came from a page that is not the app's",
                );
                return;
            }
        }
        // File reads block; the scheme handler runs on the webview's thread.
        tauri::async_runtime::spawn_blocking(move || {
            responder.respond(answer(&app, &request));
        });
    })
}

fn refuse_window(responder: tauri::UriSchemeResponder, what: &str) {
    crate::warn_limit::warn("media_protocol.window_not_allowed", what);
    responder.respond(refusal(&MediaRequestError::WindowNotAllowed.into()));
}

fn answer(app: &AppHandle, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    match serve(app, request) {
        Ok(response) => response,
        Err(refused) => {
            if let Some(kind) = refused.error.log_kind() {
                crate::warn_limit::warn(kind, "a media request was refused");
            }
            refusal(&refused)
        }
    }
}

fn serve(app: &AppHandle, request: &Request<Vec<u8>>) -> Result<Response<Vec<u8>>, Refusal> {
    let reply = if request.method() == Method::GET {
        Reply::Body
    } else if request.method() == Method::HEAD {
        Reply::Headers
    } else {
        return Err(MediaRequestError::MethodNotAllowed.into());
    };
    let state = app
        .try_state::<DesktopState>()
        .ok_or(MediaRequestError::AppNotReady)?;
    let request_path = decoded_path(request.uri().path())?;
    let requested = RequestedFile::parse(&request_path)?;
    let mut file = requested.open(&state.dirs().call_media())?;
    let file_bytes = file.opened_bytes();
    // A header that is not text is ignored, like any header the range parser does not read.
    let range_header = request
        .headers()
        .get(RANGE)
        .and_then(|value| value.to_str().ok());
    let range = byte_range(range_header, file_bytes, reply).map_err(|error| Refusal {
        error,
        file_bytes: Some(file_bytes),
    })?;
    let sent = match reply {
        Reply::Headers => Sent {
            range,
            content_bytes: part_bytes(range, file_bytes),
            file_bytes,
            body: Vec::new(),
        },
        Reply::Body => read_range(&mut file, range, file_bytes)?,
    };
    Ok(media_response(requested.kind(), sent))
}

/// The request path with its percent-encoding removed and no leading `/`.
fn decoded_path(uri_path: &str) -> Result<String, MediaRequestError> {
    let encoded = uri_path.strip_prefix('/').unwrap_or(uri_path);
    percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| MediaRequestError::BadPath)
}

fn part_bytes(range: ByteRange, file_bytes: u64) -> u64 {
    match range {
        ByteRange::Whole => file_bytes,
        ByteRange::Part { first, last } => last - first + 1,
    }
}

/// Reads the range. A file that shrank after it was opened gives the bytes still there, with
/// its length now, so the player reads a short part instead of an error.
fn read_range(
    file: &mut CallFolderFile,
    range: ByteRange,
    file_bytes: u64,
) -> Result<Sent, Refusal> {
    let first = match range {
        ByteRange::Whole => 0,
        ByteRange::Part { first, .. } => first,
    };
    let wanted_bytes = part_bytes(range, file_bytes);
    let mut body = Vec::new();
    body.try_reserve_exact(usize::try_from(wanted_bytes).unwrap_or(usize::MAX))
        .map_err(|_| MediaRequestError::ReadFailed)?;
    let read = file.file();
    read.seek(SeekFrom::Start(first))
        .and_then(|_| read.take(wanted_bytes).read_to_end(&mut body))
        .map_err(|_| MediaRequestError::ReadFailed)?;
    let body_bytes = u64::try_from(body.len()).unwrap_or(wanted_bytes);
    if body_bytes == wanted_bytes {
        return Ok(Sent {
            range,
            content_bytes: body_bytes,
            file_bytes,
            body,
        });
    }
    let file_bytes_now = file.current_bytes().unwrap_or(first + body_bytes);
    let sent_range = match (range, body_bytes.checked_sub(1)) {
        (_, None) => {
            return Err(Refusal {
                error: MediaRequestError::RangeNotSatisfiable,
                file_bytes: Some(file_bytes_now),
            });
        }
        (ByteRange::Whole, Some(_)) => ByteRange::Whole,
        (ByteRange::Part { .. }, Some(last_offset)) => ByteRange::Part {
            first,
            last: first + last_offset,
        },
    };
    Ok(Sent {
        range: sent_range,
        content_bytes: body_bytes,
        file_bytes: file_bytes_now.max(first + body_bytes),
        body,
    })
}

fn media_response(kind: MediaKind, sent: Sent) -> Response<Vec<u8>> {
    let mut response = Response::new(sent.body);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind.content_type()));
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(sent.content_bytes));
    match sent.range {
        ByteRange::Whole => {}
        ByteRange::Part { first, last } => {
            let file_bytes = sent.file_bytes;
            if let Ok(content_range) =
                HeaderValue::from_str(&format!("bytes {first}-{last}/{file_bytes}"))
            {
                headers.insert(CONTENT_RANGE, content_range);
            }
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        }
    }
    response
}

fn refusal(refused: &Refusal) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = refused.error.status();
    let headers = response.headers_mut();
    match refused.error {
        MediaRequestError::MethodNotAllowed => {
            headers.insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
        }
        MediaRequestError::RangeNotSatisfiable | MediaRequestError::RangeRequired => {
            let content_range = refused.file_bytes.and_then(|file_bytes| {
                HeaderValue::from_str(&format!("bytes */{file_bytes}")).ok()
            });
            if let Some(content_range) = content_range {
                headers.insert(CONTENT_RANGE, content_range);
            }
        }
        MediaRequestError::WindowNotAllowed
        | MediaRequestError::BadPath
        | MediaRequestError::TypeNotAllowed
        | MediaRequestError::SymlinkInPath
        | MediaRequestError::NotFound
        | MediaRequestError::ReadFailed
        | MediaRequestError::AppNotReady => {}
    }
    response
}
