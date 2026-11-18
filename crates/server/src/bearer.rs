//! Reads the bearer token from a request. The token format lives in `lifefs_store`.

use axum::http::HeaderValue;
use lifefs_store::SecretHash;

use crate::api_error::{ApiError, ErrorCode};

/// Reads `Authorization: Bearer lfs_<secret>` and hashes the secret. The scheme name matches
/// in any case, as RFC 9110 section 11.1 requires.
///
/// # Errors
/// [`ErrorCode::Unauthenticated`] when the header is missing or malformed.
pub fn presented_hash(header: Option<&HeaderValue>) -> Result<SecretHash, ApiError> {
    header
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.split_once(' '))
        .filter(|(scheme, _token)| scheme.eq_ignore_ascii_case("bearer"))
        .and_then(|(_scheme, token)| SecretHash::of_token_text(token.trim_start_matches(' ')))
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Unauthenticated,
                "Send Authorization: Bearer lfs_<token>.",
            )
        })
}
