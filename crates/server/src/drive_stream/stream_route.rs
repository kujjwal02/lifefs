//! `GET /meetings/{meeting_id}/media/{file}/stream?ticket=...`: one meeting file's bytes from
//! Drive, for a `<video src>`. The ticket opens the route in place of a bearer token, which a
//! media element cannot send; [`crate::guard`] admits it through [`admit`]. The browser's
//! `Range` goes to Drive as it is, and Drive's 206 comes back with its `Content-Range`, so the
//! player seeks as it does in a local file. The body streams block by block.
//!
//! A log line here names an error kind, never the path or the query: the query holds the ticket.

use axum::Extension;
use axum::RequestPartsExt as _;
use axum::body::Body;
use axum::extract::{Path, Query, Request};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse as _, Response};
use jiff::Timestamp;
use lifefs_media_archive::{ByteRange, DriveError, DriveMedia, MediaExtent};
use serde::Deserialize;
use utoipa::IntoParams;

use super::readers::ReadRefusal;
use super::ticket_routes::{DriveStreamFailure, MeetingFileKey, stream_failure};
use super::tickets::DriveSource;
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TicketQuery {
    /// The ticket from `POST /meetings/{meeting_id}/media/{file}/ticket`.
    pub ticket: String,
}

/// The Drive file a ticket admitted this request to.
#[derive(Debug, Clone)]
pub struct AdmittedStream(DriveSource);

/// Checks the request's ticket against the file its path names. A ticket for another file, an
/// expired one and an unknown one get the same 401, so a caller learns nothing from the reply.
///
/// # Errors
/// 422 for a path that names no meeting file, 401 for a missing or refused ticket.
pub async fn admit(
    app: &AppState,
    request: Request,
) -> Result<(AdmittedStream, Request), ApiError> {
    let (mut parts, body) = request.into_parts();
    let key: Path<MeetingFileKey> = parts.extract().await.map_err(|_rejection| {
        ApiError::new(
            ErrorCode::InvalidParams,
            "meeting_id must be a UUID and file a path segment.",
        )
    })?;
    let refused = || {
        ApiError::new(
            ErrorCode::Unauthenticated,
            "The stream ticket is not valid.",
        )
    };
    let Query(query): Query<TicketQuery> = parts.extract().await.map_err(|_rejection| refused())?;
    let binding = key.0.binding()?;
    let source = app
        .drive_stream
        .tickets
        .admit(&query.ticket, &binding, Timestamp::now())
        .ok_or_else(refused)?;
    Ok((AdmittedStream(source), Request::from_parts(parts, body)))
}

/// The bytes of one meeting file's Drive copy, the whole file or the asked range.
#[utoipa::path(
    get,
    path = "/meetings/{meeting_id}/media/{file}/stream",
    tag = "media",
    params(MeetingFileKey, TicketQuery),
    responses(
        (status = 200, description = "The whole file", content_type = "application/octet-stream"),
        (status = 206, description = "The asked range, with Drive's Content-Range", content_type = "application/octet-stream"),
        (status = 401, description = "No ticket, or one that is unknown, expired or for another file", body = ApiError),
        (status = 403, description = "The Google grant needs a new Drive sign-in, or Drive refused the file", body = ApiError),
        (status = 404, description = "Drive no longer holds the file", body = ApiError),
        (status = 416, description = "The range starts past the end of the file, or is not one byte range"),
        (status = 503, description = "Google Drive or its token endpoint cannot be reached", body = ApiError),
    )
)]
pub async fn stream_drive_media(
    Extension(AdmittedStream(source)): Extension<AdmittedStream>,
    axum::extract::State(app): axum::extract::State<AppState>,
    headers: HeaderMap,
) -> Response {
    let range = match headers.get(RANGE).map(requested_range) {
        None => None,
        Some(Some(range)) => Some(range),
        // A browser asks one range at a time; anything else gets the 416 a file server sends.
        Some(None) => return StatusCode::RANGE_NOT_SATISFIABLE.into_response(),
    };
    let readers = &app.drive_stream.readers;
    let reader = match readers.reader(source.scope).await {
        Ok(reader) => reader,
        Err(ReadRefusal::NeedsSignIn) => return failure_reply(DriveStreamFailure::NeedsSignIn),
        Err(ReadRefusal::Failed(reply)) => return reply.into_response(),
    };
    match reader.media(&source.file_id, range.as_ref()).await {
        Ok(media) => media_reply(media),
        Err(error) => {
            readers.note_refusal(source.scope, &error);
            log_stream_refused(&error);
            refusal_reply(&error)
        }
    }
}

/// `None` for a header that is no single byte range.
fn requested_range(value: &HeaderValue) -> Option<ByteRange> {
    value
        .to_str()
        .ok()
        .and_then(|text| ByteRange::parse(text).ok())
}

fn media_reply(media: DriveMedia) -> Response {
    let mut response = Response::builder()
        .header(ACCEPT_RANGES, "bytes")
        // Each ticket ends; a cached reply would outlive it.
        .header(CACHE_CONTROL, "no-store");
    response = match media.extent() {
        MediaExtent::Whole => response.status(StatusCode::OK),
        MediaExtent::Partial { content_range } => response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_RANGE, content_range.as_str()),
    };
    if let Some(length_bytes) = media.content_length_bytes() {
        response = response.header(CONTENT_LENGTH, length_bytes);
    }
    if let Some(media_type) = media.content_type() {
        response = response.header(CONTENT_TYPE, media_type);
    }
    response
        .body(Body::from_stream(media.into_bytes()))
        .unwrap_or_else(|_error| StatusCode::BAD_GATEWAY.into_response())
}

fn refusal_reply(error: &DriveError) -> Response {
    if matches!(error, DriveError::RangeNotSatisfiable) {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    match stream_failure(error) {
        Ok(failure) => failure_reply(failure),
        Err(reply) => reply.into_response(),
    }
}

fn failure_reply(failure: DriveStreamFailure) -> Response {
    let reply = match failure {
        DriveStreamFailure::NeedsSignIn => ApiError::new(
            ErrorCode::Forbidden,
            "Drive needs a new sign-in to stream this file.",
        ),
        DriveStreamFailure::NotFound => {
            ApiError::new(ErrorCode::NotFound, "Drive no longer holds this file.")
        }
        DriveStreamFailure::Refused => {
            ApiError::new(ErrorCode::Forbidden, "Drive refused access to this file.")
        }
    };
    reply.into_response()
}

fn log_stream_refused(error: &DriveError) {
    tracing::warn!(
        error.kind = error.kind(),
        "Drive gave no bytes for a streamed meeting file"
    );
}
