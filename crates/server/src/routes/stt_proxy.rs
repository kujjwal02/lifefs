//! `POST /stt/deepgram`: sends one Ogg Opus file to Deepgram's prerecorded API with the server's
//! key, so the key never leaves the server. Nothing is stored: the audio, the transcript, the key
//! and the query values pass through memory only. The log holds byte counts, statuses and
//! durations.
//!
//! While `transcription.provider` is `local` (decision 151) the route sends nothing to Deepgram
//! and answers 412, whatever route a Mac pinned for its call.
//!
//! Each device token has a request rate and a daily byte budget, so one token cannot spend the
//! key without limit. Both live in the router's [`SttProxyLimits`] and start full at each server
//! start.

use std::num::NonZeroU32;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Extension, RawQuery, State};
use axum::http::header::{CONTENT_TYPE, HeaderName, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse as _, Response};
use governor::clock::Clock as _;
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use lifefs_core::{TokenId, UPSTREAM_HEADER};
use lifefs_settings::{SecretKind, SecretSlot, TranscriptionProvider};

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::guard::Caller;

const LISTEN_URL: &str = "https://api.deepgram.com/v1/listen";

const AUDIO_CONTENT_TYPE: &str = "audio/ogg";

/// 5 minutes of 24 kbps Opus is under 1 MiB; the rest is room for Ogg framing and longer clips.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Deepgram answers a 5 minute file in seconds; this bounds a stalled connection.
const UPSTREAM_TIMEOUT_S: u64 = 120;

/// The query keys the desktop's Deepgram client sends. Another key is refused, so a device token
/// cannot turn on a Deepgram feature that stores or forwards the audio.
const ALLOWED_QUERY_KEYS: &[&str] = &[
    "model",
    "language",
    "smart_format",
    "utterances",
    "mip_opt_out",
    "diarize_model",
];

/// The name the secrets store holds the Deepgram key under.
const KEY_SECRET_NAME: &str = SecretKind::TranscriptionApiKey.as_str();

/// Requests one device token may send per minute. The job host sends one request at a time and
/// each takes seconds, so one host stays under it; a stuck retry loop does not.
const REQUESTS_PER_MINUTE: NonZeroU32 = NonZeroU32::MIN.saturating_add(29);
/// Audio one device token may send per day: about 400 hours of call audio at 24 kbps Opus.
const DAILY_BUDGET_BYTES: NonZeroU32 = NonZeroU32::MIN.saturating_add(512 * 1024 * 1024 - 1);
const BUDGET_REFILL: Duration = Duration::from_hours(24);

/// The per-device limits of the proxy route. The router makes one and hands it to this route
/// alone. Keys are device tokens, and `retain_recent` drops each one whose limits are full again,
/// so the maps stay as small as the active devices.
pub(crate) struct SttProxyLimits {
    requests: DefaultKeyedRateLimiter<TokenId>,
    bytes: DefaultKeyedRateLimiter<TokenId>,
}

impl Default for SttProxyLimits {
    fn default() -> Self {
        // One byte back every day / budget, so an empty budget is full again after a day.
        let per_byte = BUDGET_REFILL / DAILY_BUDGET_BYTES.get();
        let byte_quota = Quota::with_period(per_byte)
            .unwrap_or_else(|| Quota::per_second(DAILY_BUDGET_BYTES))
            .allow_burst(DAILY_BUDGET_BYTES);
        Self {
            requests: RateLimiter::keyed(Quota::per_minute(REQUESTS_PER_MINUTE)),
            bytes: RateLimiter::keyed(byte_quota),
        }
    }
}

// One client for the process, so requests share its connection pool and TLS sessions.
static DEEPGRAM_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(reqwest::Client::new);

/// Transcribe one Ogg Opus file with Deepgram. Device tokens open it.
#[utoipa::path(
    post,
    path = "/stt/deepgram",
    tag = "stt",
    security(("bearer" = [])),
    params(
        ("model" = Option<String>, Query, description = "Deepgram model"),
        ("language" = Option<String>, Query, description = "Deepgram language"),
        ("smart_format" = Option<String>, Query, description = "Deepgram smart_format"),
        ("utterances" = Option<String>, Query, description = "Deepgram utterances"),
        ("mip_opt_out" = Option<String>, Query, description = "Deepgram mip_opt_out"),
        ("diarize_model" = Option<String>, Query, description = "Deepgram diarize_model"),
    ),
    request_body(content = Vec<u8>, description = "One Ogg Opus file, at most 8 MiB", content_type = "audio/ogg"),
    responses(
        (status = 200, description = "Deepgram's reply, unchanged. Another Deepgram status passes through with its JSON body. Every reply from Deepgram carries the header lifefs-upstream: deepgram", content_type = "application/json"),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
        (status = 409, description = "The transcription_api_key secret is not set", body = ApiError),
        (status = 412, description = "transcription.provider is local, so no audio goes to Deepgram", body = ApiError),
        (status = 422, description = "The content type or a query key is not allowed", body = ApiError),
        (status = 429, description = "The token is over its request rate or daily byte budget. Retry-After gives the wait in seconds", body = ApiError),
        (status = 503, description = "Deepgram cannot be reached", body = ApiError),
        (status = 504, description = "Deepgram did not answer in time", body = ApiError),
    )
)]
pub async fn deepgram_listen(
    State(app): State<AppState>,
    Extension(caller): Extension<Caller>,
    Extension(limits): Extension<Arc<SttProxyLimits>>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
    audio: Bytes,
) -> Result<Response, ApiError> {
    check_content_type(&headers)?;
    let allowed_query = allowed_query(&raw_query.unwrap_or_default())?;
    check_provider(&app).await?;
    let authorization = deepgram_authorization(&app).await?;
    // After the checks and the key read, so a request refused for its form or for a missing key
    // spends nothing.
    if let Some(refusal) = limits.refusal_for(&caller, audio.len()) {
        return Ok(refusal);
    }
    let started = std::time::Instant::now();
    let upload_bytes = audio.len();

    let upstream = DEEPGRAM_CLIENT
        .post(format!("{LISTEN_URL}?{allowed_query}"))
        .timeout(Duration::from_secs(UPSTREAM_TIMEOUT_S))
        .header(reqwest::header::AUTHORIZATION, authorization)
        .header(reqwest::header::CONTENT_TYPE, AUDIO_CONTENT_TYPE)
        .body(audio)
        .send()
        .await
        .map_err(|error| upstream_failure(&error))?;
    let upstream_status = upstream.status().as_u16();
    let reply_json = upstream
        .bytes()
        .await
        .map_err(|error| upstream_failure(&error))?;

    let status = StatusCode::from_u16(upstream_status).map_err(|_invalid| {
        ApiError::new(
            ErrorCode::Unavailable,
            "Deepgram replied with an invalid status.",
        )
    })?;
    tracing::info!(
        stt.upload_bytes = upload_bytes,
        stt.upstream_status = upstream_status,
        duration_ms = started.elapsed().as_millis(),
        "Deepgram answered a proxied request"
    );
    Ok((
        status,
        [
            (CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (
                HeaderName::from_static(UPSTREAM_HEADER),
                HeaderValue::from_static("deepgram"),
            ),
        ],
        reply_json,
    )
        .into_response())
}

/// Which per-device limit refused a request.
#[derive(Debug, Clone, Copy)]
enum ProxyLimit {
    Requests,
    Bytes,
}

impl ProxyLimit {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Bytes => "bytes",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::Requests => "This device sent too many speech-to-text requests; try again later.",
            Self::Bytes => {
                "This device spent its daily speech-to-text audio budget; it refills over a day."
            }
        }
    }
}

impl SttProxyLimits {
    /// The refusal when `caller` is over a limit, or `None` when the request may go. The byte
    /// budget is charged here, before the upstream call.
    fn refusal_for(&self, caller: &Caller, audio_length: usize) -> Option<Response> {
        self.requests.retain_recent();
        self.bytes.retain_recent();
        let now = governor::clock::DefaultClock::default().now();
        if let Err(until) = self.requests.check_key(&caller.token) {
            return Some(limit_refusal(
                ProxyLimit::Requests,
                until.wait_time_from(now),
            ));
        }
        let audio_bytes = u32::try_from(audio_length).unwrap_or(u32::MAX);
        match self.bytes.check_key_n(
            &caller.token,
            NonZeroU32::new(audio_bytes).unwrap_or(NonZeroU32::MIN),
        ) {
            Ok(Ok(())) => None,
            Ok(Err(until)) => Some(limit_refusal(ProxyLimit::Bytes, until.wait_time_from(now))),
            // A body past the whole budget; the body limit keeps this from happening.
            Err(_capacity) => Some(limit_refusal(ProxyLimit::Bytes, BUDGET_REFILL)),
        }
    }
}

fn limit_refusal(limit: ProxyLimit, wait: Duration) -> Response {
    tracing::warn!(
        stt.limit = limit.as_str(),
        "a per-device limit refused a speech-to-text request"
    );
    let retry_after_s = wait
        .as_secs()
        .saturating_add(u64::from(wait.subsec_nanos() > 0));
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(RETRY_AFTER, retry_after_s.to_string())],
        axum::Json(ApiError::new(ErrorCode::Unavailable, limit.message())),
    )
        .into_response()
}

fn check_content_type(headers: &HeaderMap) -> Result<(), ApiError> {
    let is_ogg = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        // A parameter such as `; codecs=opus` does not change the media type.
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case(AUDIO_CONTENT_TYPE));
    if is_ogg {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::InvalidParams,
            format!("Content-Type must be {AUDIO_CONTENT_TYPE}."),
        ))
    }
}

/// The query to send to Deepgram: the pairs of `raw_query`, encoded again from their parsed
/// form. Deepgram then reads exactly the keys that were checked; the raw string could hold a
/// separator this parser does not split on, such as `;`, and carry a second key inside a value.
/// The error names the valid keys and never the key or value that was sent.
fn allowed_query(raw_query: &str) -> Result<String, ApiError> {
    let mut allowed = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(raw_query.as_bytes()) {
        if !ALLOWED_QUERY_KEYS.contains(&&*key) {
            return Err(ApiError::new(
                ErrorCode::InvalidParams,
                format!(
                    "The query has a key that is not allowed; valid options: {}.",
                    ALLOWED_QUERY_KEYS.join(", ")
                ),
            ));
        }
        allowed.append_pair(&key, &value);
    }
    Ok(allowed.finish())
}

/// Refuses the request while `transcription.provider` is `local`.
async fn check_provider(app: &AppState) -> Result<(), ApiError> {
    let settings =
        app.settings.settings().await.map_err(|_error| {
            ApiError::new(ErrorCode::Internal, "The settings could not be read.")
        })?;
    match settings.transcription.provider_in_effect() {
        TranscriptionProvider::Deepgram => Ok(()),
        TranscriptionProvider::Local => Err(ApiError::new(
            ErrorCode::TurnedOffInSettings,
            "transcription.provider is local, so no audio goes to Deepgram. Set it to deepgram to use the proxy.",
        )),
    }
}

/// The `Authorization` value for Deepgram, marked sensitive.
async fn deepgram_authorization(app: &AppState) -> Result<reqwest::header::HeaderValue, ApiError> {
    let key = app
        .settings
        .secret(&SecretSlot::TranscriptionApiKey)
        .await
        .map_err(|_error| {
            ApiError::new(
                ErrorCode::Internal,
                format!("The {KEY_SECRET_NAME} secret could not be read."),
            )
        })?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Conflict,
                format!(
                    "No Deepgram key ({KEY_SECRET_NAME}) is set. Add it in Settings, Notes, or with `lifefs secrets set {KEY_SECRET_NAME}`."
                ),
            )
        })?;
    let mut authorization = reqwest::header::HeaderValue::from_str(&format!(
        "Token {}",
        key.expose()
    ))
    .map_err(|_invalid| {
        ApiError::new(
            ErrorCode::Conflict,
            format!("The {KEY_SECRET_NAME} secret has a character an HTTP header cannot carry."),
        )
    })?;
    // Kept out of reqwest's debug output and any HTTP/2 header table.
    authorization.set_sensitive(true);
    Ok(authorization)
}

/// The message never carries the reqwest error text: it can hold the URL and its query values.
fn upstream_failure(error: &reqwest::Error) -> ApiError {
    if error.is_timeout() {
        ApiError::new(
            ErrorCode::Timeout,
            format!("Deepgram did not answer in {UPSTREAM_TIMEOUT_S} s."),
        )
    } else {
        ApiError::new(ErrorCode::Unavailable, "Deepgram cannot be reached.")
    }
}
