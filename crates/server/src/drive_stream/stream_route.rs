//! `GET /meetings/{meeting_id}/media/{file}/stream?ticket=...`: one meeting file's bytes from
//! Drive, for a `<video src>`. The ticket opens the route in place of a bearer token, which a
//! media element cannot send; [`crate::guard`] admits it through [`admit`]. The browser's one
//! `Range` (`bytes=a-b`, `bytes=a-` or the suffix `bytes=-n`) goes to Drive, and Drive's 206 comes
//! back with its `Content-Range`, so the player seeks as it does in a local file. Any other
//! `Range` is ignored, as HTTP allows, and the whole file streams with 200. The body streams
//! block by block. `HEAD` gets 405: it would open a Drive read only to drop it.
//!
//! A log line here names an error kind, never the path or the query: the query holds the ticket.

use axum::Extension;
use axum::RequestPartsExt as _;
use axum::body::Body;
use axum::extract::{Path, Query, Request};
use axum::http::header::{
    ACCEPT_RANGES, ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse as _, Response};
use jiff::Timestamp;
use lifefs_media_archive::{DriveError, DriveMedia, MediaExtent, RequestedRange};
use serde::Deserialize;
use utoipa::IntoParams;

use super::DriveReadScope;
use super::ticket_routes::{DriveStreamFailure, MeetingFileKey, refusal_reply, stream_failure};
use super::tickets::DriveSource;
use crate::api_error::{ApiError, ErrorCode, path_refused};
use crate::app::AppState;
use crate::routes::meetings::library_failure;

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
/// 422 for a path that names no meeting file, 401 for a missing or refused ticket or a deleted
/// meeting, 503 when the database cannot be reached.
pub async fn admit(
    app: &AppState,
    request: Request,
) -> Result<(AdmittedStream, Request), ApiError> {
    let (mut parts, body) = request.into_parts();
    let key: Path<MeetingFileKey> = parts
        .extract()
        .await
        .map_err(|rejection| path_refused(&rejection))?;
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
    // The delete route revokes its meeting's tickets, but `lifefs meetings delete` writes the
    // store from another process. So every request checks the meeting is still there.
    let is_present = app
        .library
        .meeting_detail(binding.meeting)
        .await
        .map_err(library_failure)?
        .is_some();
    if !is_present {
        app.drive_stream.tickets.revoke_meeting(binding.meeting);
        return Err(refused());
    }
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
        (status = 401, description = "No ticket, or one that is unknown, expired, for another file or for a deleted meeting", body = ApiError),
        (status = 403, description = "The Google grant needs a new Drive sign-in, or Drive refused the file", body = ApiError),
        (status = 404, description = "Drive no longer holds the file", body = ApiError),
        (status = 405, description = "HEAD: the route answers GET only"),
        (status = 416, description = "The range starts past the end of the file; Drive's Content-Range names its size"),
        (status = 503, description = "Google Drive, its token endpoint or the database cannot be reached", body = ApiError),
    )
)]
pub async fn stream_drive_media(
    Extension(AdmittedStream(source)): Extension<AdmittedStream>,
    axum::extract::State(app): axum::extract::State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    // Axum routes HEAD to a GET handler. A player never sends one here.
    if method == Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, [(ALLOW, "GET")]).into_response();
    }
    let range = headers
        .get(RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(RequestedRange::of_header);
    let readers = &app.drive_stream.readers;
    let reader = match readers.reader(&source.account, source.scope).await {
        Ok(reader) => reader,
        Err(refusal) => return refusal_reply(refusal).into_response(),
    };
    match reader.media(&source.file_id, range).await {
        Ok(media) => media_reply(media),
        Err(error) => {
            readers
                .note_refusal(source.account.as_str(), source.scope, &error)
                .await;
            log_stream_refused(&error);
            drive_refusal_reply(&error, source.scope)
        }
    }
}

fn media_reply(media: DriveMedia) -> Response {
    let mut response = Response::builder()
        .header(ACCEPT_RANGES, "bytes")
        // Each ticket ends; a cached reply would outlive it.
        .header(CACHE_CONTROL, "no-store")
        // The type is Drive's, served on the server's origin; the webview must not guess another.
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff");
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

fn drive_refusal_reply(error: &DriveError, scope: DriveReadScope) -> Response {
    if let DriveError::RangeNotSatisfiable { content_range } = error {
        let mut reply = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        if let Some(value) = content_range.as_deref().and_then(|text| text.parse().ok()) {
            reply.headers_mut().insert(CONTENT_RANGE, value);
        }
        return reply;
    }
    match stream_failure(error, scope) {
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
        DriveStreamFailure::Empty => ApiError::new(ErrorCode::NotFound, "The Drive file is empty."),
    };
    reply.into_response()
}

fn log_stream_refused(error: &DriveError) {
    tracing::warn!(
        error.kind = error.kind(),
        "Drive gave no bytes for a streamed meeting file"
    );
}
