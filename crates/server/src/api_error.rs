//! The error every route returns: a closed code that sets the HTTP status, and a sentence for
//! people. Lifted from mrec `crates/proto/src/rpc.rs` `ErrorCode` and `RpcError`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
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
