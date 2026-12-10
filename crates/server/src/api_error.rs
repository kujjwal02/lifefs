//! The error every route returns: a closed code that sets the HTTP status, and a sentence for
//! people. Lifted from mrec `crates/proto/src/rpc.rs` `ErrorCode` and `RpcError`.

use std::error::Error;

use axum::Json;
use axum::extract::path::ErrorKind;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_path_to_error::Segment;
use utoipa::ToSchema;

/// Failure kinds. Clients decide wording and retry behaviour from these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The path, query or body does not parse or fails validation.
    InvalidParams,
    /// No bearer token, a malformed one, or one the server does not know.
    Unauthenticated,
    /// The token is valid, but none of its scopes opens this route.
    Forbidden,
    NotFound,
    /// Not possible in the current state.
    Conflict,
    /// A server setting rules the request out, such as the Deepgram proxy while
    /// `transcription.provider` is `local`.
    TurnedOffInSettings,
    /// The database or another needed service cannot be reached.
    Unavailable,
    /// The operation took too long.
    Timeout,
    /// Cancelled by shutdown.
    Cancelled,
    /// Too much work runs already, such as the cap on Ask turns. Try again later.
    Busy,
    /// Anything else; the server log has the error kind.
    Internal,
}

impl ErrorCode {
    #[must_use]
    pub const fn status(self) -> StatusCode {
        match self {
            Self::InvalidParams => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::TurnedOffInSettings => StatusCode::PRECONDITION_FAILED,
            // A shutdown cancels work the client may send again to another start.
            Self::Unavailable | Self::Cancelled => StatusCode::SERVICE_UNAVAILABLE,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::Busy => StatusCode::TOO_MANY_REQUESTS,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// Why a request failed. Messages are short, hold no secrets and no observation content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema, thiserror::Error)]
#[error("{code:?}: {message}")]
pub struct ApiError {
    pub code: ErrorCode,
    /// A sentence a client can show as is.
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.code.status(), Json(self)).into_response()
    }
}

/// A path that does not parse, as a fixed sentence with the parameter name. Axum's own text
/// quotes the value sent.
#[must_use]
pub(crate) fn path_refused(rejection: &PathRejection) -> ApiError {
    path_refused_among(rejection, &[])
}

/// A closed input and what a refusal says about it. The valid values come from the type
/// (`strum::VariantNames`), so they never drift from what serde accepts. The sentence never
/// quotes the value sent.
#[derive(Debug, Clone)]
pub(crate) struct ClosedInput {
    /// The parameter name, or the body field path such as `value.provider`.
    name: &'static str,
    expected: String,
}

impl ClosedInput {
    /// An input that must be one of `options`.
    pub(crate) fn one_of(name: &'static str, options: &[&str]) -> Self {
        Self {
            name,
            expected: format!("must be one of: {}.", options.join(", ")),
        }
    }

    /// An input whose refusal needs its own sentence, for a path serde reports for several
    /// causes. `expected` continues "The body field `name` ...".
    pub(crate) fn with_expected(name: &'static str, expected: String) -> Self {
        Self { name, expected }
    }

    fn refusal(&self, part: &str) -> ApiError {
        ApiError::new(
            ErrorCode::InvalidParams,
            format!("The {part} `{}` {}", self.name, self.expected),
        )
    }
}

/// [`path_refused`] that lists the valid values when the refused parameter is in `closed`.
#[must_use]
pub(crate) fn path_refused_among(rejection: &PathRejection, closed: &[ClosedInput]) -> ApiError {
    let key = match rejection {
        PathRejection::FailedToDeserializePathParams(failure) => match failure.kind() {
            ErrorKind::ParseErrorAtKey { key, .. }
            | ErrorKind::DeserializeError { key, .. }
            | ErrorKind::InvalidUtf8InPathParam { key } => Some(key.as_str()),
            // Axum marks the kind non_exhaustive, so a later kind lands here without a name.
            ErrorKind::WrongNumberOfParameters { .. }
            | ErrorKind::ParseErrorAtIndex { .. }
            | ErrorKind::ParseError { .. }
            | ErrorKind::UnsupportedType { .. }
            | ErrorKind::Message(_)
            | _ => None,
        },
        // Axum marks the rejection non_exhaustive, so a later variant lands here without a name.
        PathRejection::MissingPathParams(_) | _ => None,
    };
    if let Some(known) = key.and_then(|key| closed.iter().find(|known| known.name == key)) {
        return known.refusal("path parameter");
    }
    let message = key.map_or_else(
        || "The path does not match this route.".to_owned(),
        |key| format!("The path parameter `{key}` is not of the documented type."),
    );
    ApiError::new(ErrorCode::InvalidParams, message)
}

/// A query string that does not parse, as a fixed sentence with the field path. Axum's own text
/// can quote the value sent, such as a search text.
#[must_use]
pub(crate) fn query_refused(rejection: &QueryRejection) -> ApiError {
    let field = field_path::<serde::de::value::Error>(rejection);
    field_refused(InputPart::Query, field.as_deref())
}

/// A JSON body that does not parse, as a fixed sentence with the field path. Axum's own text can
/// quote the value sent, and a body can hold names or note text.
#[must_use]
pub(crate) fn body_refused(rejection: &JsonRejection) -> ApiError {
    body_refused_among(rejection, &[])
}

/// [`body_refused`] that lists the valid values when the refused field is in `closed`.
#[must_use]
pub(crate) fn body_refused_among(rejection: &JsonRejection, closed: &[ClosedInput]) -> ApiError {
    match rejection {
        JsonRejection::JsonDataError(_) => {
            let field = field_path::<serde_json::Error>(rejection);
            if let Some(known) = field
                .as_deref()
                .and_then(|field| closed.iter().find(|known| known.name == field))
            {
                return known.refusal("body field");
            }
            field_refused(InputPart::Body, field.as_deref())
        }
        JsonRejection::JsonSyntaxError(_) => {
            ApiError::new(ErrorCode::InvalidParams, "The body is not valid JSON.")
        }
        JsonRejection::MissingJsonContentType(_) => ApiError::new(
            ErrorCode::InvalidParams,
            "The body needs the header Content-Type: application/json.",
        ),
        // Axum marks the rejection non_exhaustive; a later variant also means an unread body.
        JsonRejection::BytesRejection(_) | _ => {
            ApiError::new(ErrorCode::InvalidParams, "The body could not be read.")
        }
    }
}

/// The part of a request that holds named fields.
#[derive(Debug, Clone, Copy)]
pub(crate) enum InputPart {
    Query,
    Body,
}

impl InputPart {
    const fn noun(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Body => "body",
        }
    }
}

/// The answer when a body or query fails at `field`, `None` for the top level. serde names a
/// missing field in its message, not in the path, so the sentence covers all three causes.
#[must_use]
pub(crate) fn field_refused(part: InputPart, field: Option<&str>) -> ApiError {
    let part = part.noun();
    let message = field.map_or_else(
        || format!("The {part} is missing a field, has an unknown one, or is not of the documented shape."),
        |field| format!("The {part} field `{field}`, or a field inside it, is missing, unknown or of the wrong type."),
    );
    ApiError::new(ErrorCode::InvalidParams, message)
}

/// The field path `serde_path_to_error` recorded under `rejection`, `None` at the top level.
fn field_path<E: Error + 'static>(rejection: &(dyn Error + 'static)) -> Option<String> {
    std::iter::successors(Some(rejection), |&error| error.source())
        .find_map(|error| error.downcast_ref::<serde_path_to_error::Error<E>>())
        .and_then(|error| named_field(error.path()))
}

/// `path` as text, `None` at the top level. Also `None` when a key or variant is not a plain
/// `snake_case` name: `serde_path_to_error` records a key before the field visitor refuses it,
/// so an unknown key or a map key is text the client chose, and a reply never quotes that.
#[must_use]
pub(crate) fn named_field(path: &serde_path_to_error::Path) -> Option<String> {
    let is_plain = |name: &str| {
        name.chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && name.len() <= 64
            && name.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
            })
    };
    let mut segments = path.iter().peekable();
    segments.peek()?;
    segments
        .all(|segment| match segment {
            Segment::Seq { .. } => true,
            Segment::Map { key } => is_plain(key),
            Segment::Enum { variant } => is_plain(variant),
            Segment::Unknown => false,
        })
        .then(|| path.to_string())
}
