//! The `lifefs-media` URI scheme: the webview's player reads call media through it, one byte
//! range at a time; a request with no `Range` gets the whole file. A request names a call folder and a path inside it; nothing outside the call
//! media folder is ever read, and nothing is written or deleted here.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Component, Path, PathBuf};

use lifefs_core::{MediaLink, MediaTarget};
use tauri::http::header::{
    ACCEPT_RANGES, ALLOW, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ORIGIN, RANGE,
};
use tauri::http::{HeaderValue, Method, Request, Response, StatusCode};
use tauri::{AppHandle, Manager as _};

use crate::DesktopState;

/// The scheme name the frontend passes to `convertFileSrc`.
const SCHEME: &str = "lifefs-media";

/// The most bytes one response holds. A seek in a long video then never loads the whole file in
/// memory; the webview asks for the next part.
const PART_CAP_BYTES: u64 = 4 * 1024 * 1024;

/// The bytes one read call asks for when a request with no `Range` gets the whole file.
const WHOLE_READ_CHUNK_BYTES: usize = 1024 * 1024;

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
    #[error("the path leaves its call folder")]
    OutsideCallMedia,
    #[error("no regular file is at the path")]
    NotFound,
    #[error("the Range header is not one satisfiable bytes range")]
    RangeNotSatisfiable,
}

impl MediaRequestError {
    fn status(self) -> StatusCode {
        match self {
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::BadPath => StatusCode::BAD_REQUEST,
            Self::WindowNotAllowed | Self::TypeNotAllowed | Self::OutsideCallMedia => {
                StatusCode::FORBIDDEN
            }
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::RangeNotSatisfiable => StatusCode::RANGE_NOT_SATISFIABLE,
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
            Self::OutsideCallMedia => Some("media_protocol.outside_call_media"),
            Self::NotFound | Self::RangeNotSatisfiable => None,
        }
    }
}

/// The bytes of the file one response carries. `first` and `last` are inclusive offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    Whole,
    Part { first: u64, last: u64 },
}

/// The media kinds the player may read. A file of any other kind in a call folder (notes,
/// transcripts, manifests) is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaKind {
    Mp4,
    M4a,
    Wav,
    Webm,
    Mov,
    Ogg,
    Opus,
    Flac,
    Mp3,
}

impl MediaKind {
    const ALL: [Self; 9] = [
        Self::Mp4,
        Self::M4a,
        Self::Wav,
        Self::Webm,
        Self::Mov,
        Self::Ogg,
        Self::Opus,
        Self::Flac,
        Self::Mp3,
    ];

    fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::M4a => "audio/mp4",
            Self::Wav => "audio/wav",
            Self::Webm => "video/webm",
            Self::Mov => "video/quicktime",
            Self::Ogg | Self::Opus => "audio/ogg",
            Self::Flac => "audio/flac",
            Self::Mp3 => "audio/mpeg",
        }
    }

    fn of(path: &Path) -> Result<Self, MediaRequestError> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .ok_or(MediaRequestError::TypeNotAllowed)?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.extension().eq_ignore_ascii_case(extension))
            .ok_or(MediaRequestError::TypeNotAllowed)
    }
}

/// Adds the `lifefs-media` scheme to the app.
#[must_use]
pub fn register(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    builder.register_asynchronous_uri_scheme_protocol(SCHEME, |context, request, responder| {
        // Only the main window has a player. The tray, Settings and the inspector get no media.
        if context.webview_label() != crate::windows::MAIN {
            crate::log::warn(
                "media_protocol.window_not_allowed",
                "a media request came from a window with no player",
            );
            responder.respond(refusal(MediaRequestError::WindowNotAllowed, None));
            return;
        }
        let app = context.app_handle().clone();
        // The label belongs to the webview, not to the page in it. A page from another origin in
        // the main webview gets no media.
        if let Some(origin) = request.headers().get(ORIGIN) {
            let is_app_page = origin
                .to_str()
                .ok()
                .and_then(|origin| url::Url::parse(origin).ok())
                .is_some_and(|origin| crate::windows::is_app_origin(&app, &origin));
            if !is_app_page {
                crate::log::warn(
                    "media_protocol.window_not_allowed",
                    "a media request came from a page that is not the app's",
                );
                responder.respond(refusal(MediaRequestError::WindowNotAllowed, None));
                return;
            }
        }
        // File reads block; the scheme handler runs on the webview's thread.
        tauri::async_runtime::spawn_blocking(move || {
            responder.respond(answer(&app, &request));
        });
    })
}

fn answer(app: &AppHandle, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    match serve(app, request) {
        Ok(response) => response,
        Err((error, file_bytes)) => {
            if let Some(kind) = error.log_kind() {
                crate::log::warn(kind, "a media request was refused");
            }
            refusal(error, file_bytes)
        }
    }
}

/// The error side carries the file's length when it is known, for the 416 `Content-Range`.
fn serve(
    app: &AppHandle,
    request: &Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, (MediaRequestError, Option<u64>)> {
    let has_body = request.method() == Method::GET;
    if !has_body && request.method() != Method::HEAD {
        return Err((MediaRequestError::MethodNotAllowed, None));
    }
    let state = app
        .try_state::<DesktopState>()
        .ok_or((MediaRequestError::NotFound, None))?;
    let calls_dir = state.dirs().call_media();
    let request_path = decoded_path(request.uri().path()).map_err(|error| (error, None))?;
    let file_path = resolve(&calls_dir, &request_path).map_err(|error| (error, None))?;
    let kind = MediaKind::of(&file_path).map_err(|error| (error, None))?;
    let mut file = File::open(&file_path).map_err(|_| (MediaRequestError::NotFound, None))?;
    let file_bytes = file
        .metadata()
        .map_err(|_| (MediaRequestError::NotFound, None))?
        .len();
    let range_header = match request.headers().get(RANGE) {
        // A header that is not text is malformed; the empty text fails the parse the same way.
        Some(value) => Some(value.to_str().unwrap_or_default()),
        None => None,
    };
    let range = byte_range(range_header, file_bytes).map_err(|error| (error, Some(file_bytes)))?;
    let (first, part_bytes) = match range {
        ByteRange::Whole => (0, file_bytes),
        ByteRange::Part { first, last } => (first, last - first + 1),
    };
    let body = match (has_body, range) {
        (false, ByteRange::Whole | ByteRange::Part { .. }) => Vec::new(),
        (true, ByteRange::Whole) => {
            read_whole(&mut file, file_bytes).map_err(|error| (error, Some(file_bytes)))?
        }
        (true, ByteRange::Part { .. }) => {
            read_part(&mut file, first, part_bytes).map_err(|error| (error, Some(file_bytes)))?
        }
    };
    Ok(media_response(kind, range, part_bytes, file_bytes, body))
}

/// The request path with its percent-encoding removed and no leading `/`.
fn decoded_path(uri_path: &str) -> Result<String, MediaRequestError> {
    let encoded = uri_path.strip_prefix('/').unwrap_or(uri_path);
    percent_encoding::percent_decode_str(encoded)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| MediaRequestError::BadPath)
}

/// The file a request names, as a canonical path inside its call folder under `calls_dir`.
///
/// # Errors
///
/// Fails when the path is not `<call folder>/<plain components>`, names a file type the player
/// does not read, leaves its call folder through a symlink, or is not a regular file.
pub fn resolve(calls_dir: &Path, request_path: &str) -> Result<PathBuf, MediaRequestError> {
    if request_path.contains(['\\', '\0']) {
        return Err(MediaRequestError::BadPath);
    }
    let (folder_name, relative_path) = request_path
        .split_once('/')
        .ok_or(MediaRequestError::BadPath)?;
    // The link type owns the rule for a call folder name: one plain component, no leading dot.
    MediaLink::new(folder_name, MediaTarget::Folder).map_err(|_| MediaRequestError::BadPath)?;
    if relative_path.is_empty() || !relative_path.split('/').all(is_plain_component) {
        return Err(MediaRequestError::BadPath);
    }
    // Checked before any file system call, so a refused type never reveals whether a file exists.
    MediaKind::of(Path::new(relative_path))?;

    let canonical_calls_dir = calls_dir
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    let canonical_folder = canonical_calls_dir
        .join(folder_name)
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    let canonical_file = canonical_folder
        .join(relative_path)
        .canonicalize()
        .map_err(|_| MediaRequestError::NotFound)?;
    // `canonicalize` follows symlinks, so a link that points out of the folder fails here.
    if !canonical_folder.starts_with(&canonical_calls_dir)
        || canonical_folder == canonical_calls_dir
        || !canonical_file.starts_with(&canonical_folder)
    {
        return Err(MediaRequestError::OutsideCallMedia);
    }
    // A symlink named `x.mp4` may point at a file of another type in the same folder.
    MediaKind::of(&canonical_file)?;
    let is_regular_file = canonical_file
        .metadata()
        .map_err(|_| MediaRequestError::NotFound)?
        .is_file();
    if is_regular_file {
        Ok(canonical_file)
    } else {
        Err(MediaRequestError::NotFound)
    }
}

// One name with no meaning to the file system: not empty, not `.` or `..`, not a root or a drive.
fn is_plain_component(component: &str) -> bool {
    let mut parts = Path::new(component).components();
    let is_one_name = match parts.next() {
        Some(Component::Normal(name)) => name == component,
        Some(
            Component::Prefix(_) | Component::RootDir | Component::CurDir | Component::ParentDir,
        )
        | None => false,
    };
    is_one_name && parts.next().is_none()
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
        (None, None) | (None, Some(0)) => return Err(unsatisfiable),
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

fn read_part(file: &mut File, first: u64, part_bytes: u64) -> Result<Vec<u8>, MediaRequestError> {
    let buffer_bytes = usize::try_from(part_bytes).map_err(|_| MediaRequestError::NotFound)?;
    let mut part = vec![0; buffer_bytes];
    file.seek(SeekFrom::Start(first))
        .and_then(|_| file.read_exact(&mut part))
        // The file shrank or went away after the length was read.
        .map_err(|_| MediaRequestError::NotFound)?;
    Ok(part)
}

/// The whole file, read one chunk at a time so no single read call spans a long video.
fn read_whole(file: &mut File, file_bytes: u64) -> Result<Vec<u8>, MediaRequestError> {
    let body_bytes = usize::try_from(file_bytes).map_err(|_| MediaRequestError::NotFound)?;
    let mut body = Vec::new();
    body.try_reserve_exact(body_bytes)
        .map_err(|_| MediaRequestError::NotFound)?;
    let mut chunk = vec![0; WHOLE_READ_CHUNK_BYTES];
    file.seek(SeekFrom::Start(0))
        .map_err(|_| MediaRequestError::NotFound)?;
    // `take` stops at the length the headers state, even when the file grew after it was read.
    let mut rest = file.take(file_bytes);
    loop {
        let read_bytes = rest
            .read(&mut chunk)
            .map_err(|_| MediaRequestError::NotFound)?;
        if read_bytes == 0 {
            break;
        }
        body.extend_from_slice(chunk.get(..read_bytes).unwrap_or_default());
    }
    // The file shrank after the length was read; the stated `Content-Length` would be wrong.
    if body.len() == body_bytes {
        Ok(body)
    } else {
        Err(MediaRequestError::NotFound)
    }
}

fn media_response(
    kind: MediaKind,
    range: ByteRange,
    part_bytes: u64,
    file_bytes: u64,
    body: Vec<u8>,
) -> Response<Vec<u8>> {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind.content_type()));
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(part_bytes));
    match range {
        ByteRange::Whole => {}
        ByteRange::Part { first, last } => {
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

fn refusal(error: MediaRequestError, file_bytes: Option<u64>) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = error.status();
    let headers = response.headers_mut();
    match error {
        MediaRequestError::MethodNotAllowed => {
            headers.insert(ALLOW, HeaderValue::from_static("GET, HEAD"));
        }
        MediaRequestError::RangeNotSatisfiable => {
            let content_range = file_bytes.and_then(|file_bytes| {
                HeaderValue::from_str(&format!("bytes */{file_bytes}")).ok()
            });
            if let Some(content_range) = content_range {
                headers.insert(CONTENT_RANGE, content_range);
            }
        }
        MediaRequestError::WindowNotAllowed
        | MediaRequestError::BadPath
        | MediaRequestError::TypeNotAllowed
        | MediaRequestError::OutsideCallMedia
        | MediaRequestError::NotFound => {}
    }
    response
}
