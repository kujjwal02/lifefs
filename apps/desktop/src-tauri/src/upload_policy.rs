//! What an upload failure means for the row and the drainer. The answers that are about the row's
//! own bytes (409, 413, and 422 with the server's `invalid_params` body) are `RowFault`s from
//! `server`; everything else lands here.

use std::time::Duration;

use reqwest::StatusCode;

use crate::outbox_drain::{BatchEnd, PauseCause};
use crate::server::{ServerClient, ServerError};

const FIRST_ROW_RETRY: Duration = Duration::from_secs(1);
const MAX_ROW_RETRY: Duration = Duration::from_mins(5);

/// An upload failure that is not about the row's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFailure {
    /// The server is not set up for this app. Sending other rows cannot help.
    Misconfigured(PauseCause),
    /// A transport failure, a timeout, a rate limit or a 5xx: the row or the whole server.
    Unexplained,
}

#[must_use]
pub fn row_failure(error: &ServerError) -> RowFailure {
    match error {
        ServerError::NoToken => RowFailure::Misconfigured(PauseCause::NoToken),
        ServerError::TokenFileExposed => RowFailure::Misconfigured(PauseCause::TokenFileExposed),
        ServerError::Refused(_) => RowFailure::Misconfigured(PauseCause::TokenRefused),
        ServerError::Transport(_) | ServerError::Reply(_) => RowFailure::Unexplained,
        ServerError::Status(status) => status_failure(*status),
    }
}

fn status_failure(status: StatusCode) -> RowFailure {
    let is_transient = status.is_server_error()
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS;
    if is_transient {
        RowFailure::Unexplained
    } else {
        RowFailure::Misconfigured(PauseCause::NotLifefs)
    }
}

/// Asks `GET /health` whether the server works. `Err` holds how the batch ends when it does not.
///
/// # Errors
///
/// `BatchEnd::ServerDown` when the server or its database is down, `Misconfigured` when the
/// health check itself names a setup fault.
pub async fn server_check(server: &ServerClient) -> Result<(), BatchEnd> {
    match server.health().await {
        Ok(()) => Ok(()),
        Err(error) => match row_failure(&error) {
            RowFailure::Misconfigured(cause) => Err(BatchEnd::Misconfigured(cause)),
            RowFailure::Unexplained => Err(BatchEnd::ServerDown),
        },
    }
}

/// How long a row waits after its `failed_attempts`-th failure: 1 s, doubling, at most 5 min.
#[must_use]
pub fn row_retry_delay(failed_attempts: u32) -> Duration {
    let doublings = failed_attempts.saturating_sub(1).min(16);
    FIRST_ROW_RETRY
        .saturating_mul(1 << doublings)
        .min(MAX_ROW_RETRY)
}
