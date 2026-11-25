//! `POST /meetings/{meeting_id}/media/{file}/ticket`, its renewal, and
//! `GET /google/drive/stream-access`. The main window asks a ticket before it points a `<video>`
//! at the stream route. The issue checks that Drive gives the file to the server's token, so a
//! file the player cannot stream shows its fallback at once, with the reason.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse as _, Response};
use jiff::Timestamp;
use lifefs_core::{DriveFileId, MediaPath, MeetingId};
use lifefs_media_archive::{ByteRange, DriveClient, DriveError};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::locate::{DriveCopy, drive_copy};
use super::readers::{DriveStreamAccess, ReadRefusal};
use super::tickets::{DriveSource, TicketBinding};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

/// The meeting file a ticket or a stream names. `file` is the file's path in the call folder,
/// percent-encoded into one path segment.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub struct MeetingFileKey {
    /// The meeting's id.
    pub meeting_id: Uuid,
    /// The file's `relative_path`, with `/` sent as `%2F`.
    pub file: String,
}

impl MeetingFileKey {
    pub fn binding(self) -> Result<TicketBinding, ApiError> {
        let file = MediaPath::parse(&self.file).map_err(|_error| {
            ApiError::new(
                ErrorCode::InvalidParams,
                "file must be a relative path inside the call folder.",
            )
        })?;
        Ok(TicketBinding {
            meeting: MeetingId::from_uuid(self.meeting_id),
            file,
        })
    }
}

pub fn binding_of(
    path: Result<Path<MeetingFileKey>, PathRejection>,
) -> Result<TicketBinding, ApiError> {
    let Path(key) = path.map_err(|_rejection| {
        ApiError::new(
            ErrorCode::InvalidParams,
            "meeting_id must be a UUID and file a path segment.",
        )
    })?;
    key.binding()
}

/// Why Drive gives the server no bytes of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DriveStreamFailure {
    /// The Google grant lacks the Drive scope the file needs: the owner signs in to Drive again.
    NeedsSignIn,
    /// Drive no longer holds the file, or holds it in the trash.
    NotFound,
    /// Drive refused the server's token for this file.
    Refused,
}

/// A stream ticket, or why the file cannot stream. No `Debug`: one variant holds a ticket.
#[derive(Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamTicketReply {
    Granted {
        /// Opens this one file until `expires_at`. Never logged.
        ticket: String,
        expires_at: Timestamp,
        /// The stream route's path with the ticket, to append to the server's base URL.
        stream_path: String,
    },
    Unavailable {
        failure: DriveStreamFailure,
    },
}

/// The ticket to keep open.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamTicketRenewal {
    pub ticket: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StreamTicketRenewed {
    pub expires_at: Timestamp,
}

/// A ticket that opens one meeting file's Drive copy for the stream route.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/media/{file}/ticket",
    tag = "media",
    security(("bearer" = [])),
    params(MeetingFileKey),
    responses(
        (status = 200, description = "A ticket, or why Drive gives no bytes of the file", body = StreamTicketReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "No such meeting, or its recording has no Drive copy of the file", body = ApiError),
        (status = 409, description = "The Google OAuth client id or secret is not set", body = ApiError),
        (status = 422, description = "meeting_id is not a UUID, or file is no relative path", body = ApiError),
        (status = 503, description = "The database, Google's token endpoint or Drive cannot be reached", body = ApiError),
    )
)]
pub async fn issue_stream_ticket(
    State(app): State<AppState>,
    path: Result<Path<MeetingFileKey>, PathRejection>,
) -> Result<Response, ApiError> {
    let binding = binding_of(path)?;
    let copy = drive_copy(&app, &binding).await?;
    let scope = copy.scope();
    let reader = match app.drive_stream.readers.reader(scope).await {
        Ok(reader) => reader,
        Err(ReadRefusal::NeedsSignIn) => return Ok(unavailable(DriveStreamFailure::NeedsSignIn)),
        Err(ReadRefusal::Failed(reply)) => return Err(reply),
    };
    let file_id = match readable_file(&reader, copy).await {
        Ok(file_id) => file_id,
        Err(error) => {
            app.drive_stream.readers.note_refusal(scope, &error);
            return stream_failure(&error).map(unavailable);
        }
    };
    let stream_path = stream_path(&binding);
    let (ticket, expires_at) = app
        .drive_stream
        .tickets
        .issue(binding, DriveSource { file_id, scope }, Timestamp::now())
        .map_err(|_error| ApiError::new(ErrorCode::Internal, "No ticket could be made."))?;
    let reply = StreamTicketReply::Granted {
        stream_path: format!("{stream_path}?ticket={}", ticket.expose()),
        ticket: ticket.expose().to_owned(),
        expires_at,
    };
    Ok(not_stored(reply))
}

/// The Drive id of the copy, once Drive has shown it gives the server its bytes. An imported
/// file costs a one-byte read; an archived one a folder walk that checks size and SHA-256.
async fn readable_file(reader: &DriveClient, copy: DriveCopy) -> Result<DriveFileId, DriveError> {
    match copy {
        DriveCopy::Imported(file_id) => {
            let first_byte = ByteRange::parse("bytes=0-0")?;
            reader.media(&file_id, Some(&first_byte)).await?;
            Ok(file_id)
        }
        DriveCopy::Archived { folder, file } => reader.archived_file(&folder, &file).await,
    }
}

/// The failure the player shows, or the error reply for a fault the owner cannot act on here.
pub fn stream_failure(error: &DriveError) -> Result<DriveStreamFailure, ApiError> {
    match error {
        DriveError::SignInAgain | DriveError::AccessTokenExpired => {
            Ok(DriveStreamFailure::NeedsSignIn)
        }
        // An empty file has no first byte to play.
        DriveError::NotFound { .. } | DriveError::Trashed | DriveError::RangeNotSatisfiable => {
            Ok(DriveStreamFailure::NotFound)
        }
        DriveError::QuotaExceeded | DriveError::Other { .. } => Ok(DriveStreamFailure::Refused),
        DriveError::Network { .. } => Err(ApiError::new(
            ErrorCode::Unavailable,
            "Google Drive cannot be reached.",
        )),
        DriveError::MalformedReply { .. } => Err(ApiError::new(
            ErrorCode::Internal,
            "Google Drive sent a reply that is not valid.",
        )),
    }
}

/// `/meetings/{meeting_id}/media/{file}/stream`, with the file's `/` encoded so the path keeps
/// one segment for it.
fn stream_path(binding: &TicketBinding) -> String {
    let segments = [
        "meetings".to_owned(),
        binding.meeting.as_uuid().to_string(),
        "media".to_owned(),
        binding.file.as_str().to_owned(),
        "stream".to_owned(),
    ];
    segments
        .iter()
        .map(|segment| percent_encoding::utf8_percent_encode(segment, SEGMENT).to_string())
        .fold(String::new(), |path, segment| path + "/" + &segment)
}

/// Everything but the URL-safe characters, so `/`, `?`, `#` and `%` in a file name stay inside
/// its segment.
const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn unavailable(failure: DriveStreamFailure) -> Response {
    not_stored(StreamTicketReply::Unavailable { failure })
}

/// Keeps a live ticket open for another ten minutes, so the stream URL stays the same.
#[utoipa::path(
    post,
    path = "/meetings/{meeting_id}/media/{file}/ticket/renewal",
    tag = "media",
    security(("bearer" = [])),
    params(MeetingFileKey),
    request_body = StreamTicketRenewal,
    responses(
        (status = 200, description = "The ticket's new end", body = StreamTicketRenewed),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
        (status = 404, description = "The ticket is unknown, expired, or opens another file: ask a new one", body = ApiError),
        (status = 422, description = "The path or body is not valid", body = ApiError),
    )
)]
pub async fn renew_stream_ticket(
    State(app): State<AppState>,
    path: Result<Path<MeetingFileKey>, PathRejection>,
    body: Result<Json<StreamTicketRenewal>, JsonRejection>,
) -> Result<Json<StreamTicketRenewed>, ApiError> {
    let binding = binding_of(path)?;
    let Json(renewal) = body.map_err(|_rejection| {
        ApiError::new(ErrorCode::InvalidParams, "The body must be { ticket }.")
    })?;
    let expires_at = app
        .drive_stream
        .tickets
        .renew(&renewal.ticket, &binding, Timestamp::now())
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::NotFound,
                "The ticket is unknown or expired. Ask a new one.",
            )
        })?;
    Ok(Json(StreamTicketRenewed { expires_at }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DriveStreamAccessReply {
    pub access: DriveStreamAccess,
}

/// Whether the Google grant lets the app stream meeting-capture's Drive uploads.
#[utoipa::path(
    get,
    path = "/google/drive/stream-access",
    tag = "google",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The stream access since the server started", body = DriveStreamAccessReply),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token's scopes do not open this route", body = ApiError),
    )
)]
pub async fn drive_stream_access(State(app): State<AppState>) -> Json<DriveStreamAccessReply> {
    Json(DriveStreamAccessReply {
        access: app.drive_stream.readers.access(),
    })
}

/// The reply with `Cache-Control: no-store`, so no cache keeps a ticket.
fn not_stored(reply: StreamTicketReply) -> Response {
    (
        [(CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(reply),
    )
        .into_response()
}
