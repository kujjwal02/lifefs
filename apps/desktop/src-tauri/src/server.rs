//! The Rust side's client for the lifefs server: the routes the background tasks need (the
//! updater's live-call check, the note watcher, the tray menu and the outbox drainer). The
//! webview has its own client from `@lifefs/api-client`.
//!
//! The pause routes are not on the server yet. Last notes come from `GET /calls/recent`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, JobKind, SourceKind};
use reqwest::StatusCode;
use serde::Deserialize;
use url::Url;

use lifefs_device_token::{DeviceToken, DeviceTokenProblem};
use lifefs_outbox::RowFault;

mod notes_settings;
mod recent_calls;
mod source_switch;
mod token_file;
use recent_calls::{RECENT_CALL_WINDOW, RecentCallReply};
pub use source_switch::SourceSwitchOutcome;
pub use token_file::device_token_path;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_BASE_URL: &str = "http://127.0.0.1:7420";
/// Overrides the server address, for a server on another port or behind a tunnel.
pub const SERVER_URL_VARIABLE: &str = "LIFEFS_SERVER_URL";

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("the server could not be reached: {0}")]
    Transport(#[source] reqwest::Error),
    #[error("the server refused the device token ({0})")]
    Refused(StatusCode),
    #[error("the server answered {0}")]
    Status(StatusCode),
    #[error("the server's reply did not parse: {0}")]
    Reply(#[source] reqwest::Error),
    #[error("no usable device token: the file is missing, empty, unreadable or malformed")]
    NoToken,
    #[error("the device token file is readable by group or others, or owned by another user")]
    TokenFileExposed,
}

impl ServerError {
    /// A closed code for `error.kind`, so logs never carry the server's text.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Transport(_) => "server.unreachable",
            Self::Refused(_) => "server.token_refused",
            Self::Status(_) => "server.status",
            Self::Reply(_) => "server.reply_invalid",
            Self::NoToken => "server.no_token",
            Self::TokenFileExposed => "server.token_file_exposed",
        }
    }
}

/// A call the server holds in `Detected`, `Recording` or `Paused`: the server's `CallView` from
/// `GET /calls/live`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveCall {
    pub id: String,
    pub source: SourceKind,
    pub title: Option<String>,
    pub status: LiveCallStatus,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    /// The capture session linked to the call last.
    pub session_id: String,
    /// Every session still attached to the call. Stop relays to each, since two tabs on one
    /// meeting share a call.
    pub session_ids: Vec<String>,
    pub observation_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveCallStatus {
    Detected { last_heard_at: Timestamp },
    Recording { last_heard_at: Timestamp },
    Paused { last_heard_at: Timestamp },
}

/// One of the last notes, newest first.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentNote {
    pub meeting_id: String,
    pub title: String,
    pub ended_at: Timestamp,
    pub note: NoteState,
}

/// Where a call's note stands. A failed summary still leaves a note with the transcript; a
/// failed note has none. `Cancelled`: a person cancelled a job, and nothing runs until a retry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoteState {
    Ready { path: String },
    Writing,
    TooShort,
    SummaryFailed { path: String, job_id: String },
    NoteFailed { job_id: String },
    Cancelled,
}

/// A job in `failed`, from `GET /jobs?state=failed`. The reply holds more fields; the watcher
/// reads these.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FailedJob {
    pub id: i64,
    pub kind: JobKind,
}

/// One source's connection state.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceHealth {
    pub source: SourceKind,
    pub connection: SourceConnection,
    pub last_synced_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceConnection {
    NeedsAuth,
    Healthy,
    Degraded,
    Paused,
}

/// How the server answered an observation upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadOutcome {
    /// Inserted, or the same bytes were already stored.
    Stored,
    /// Refused for good: sending again cannot help.
    Refused(RowFault),
}

/// The error body of the server's `ApiError`. Only the code is read: the message is for people and
/// never reaches a log.
#[derive(Deserialize)]
struct ErrorReply {
    code: ReplyCode,
}

/// The server's `ErrorCode` values this client tells apart. Any other code lands in `Other`.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReplyCode {
    /// The path, query or body does not parse or fails validation (HTTP 422).
    InvalidParams,
    /// The thing the path names does not exist (HTTP 404).
    NotFound,
    #[serde(other)]
    Other,
}

#[derive(serde::Serialize)]
struct ObservationBody<'a> {
    stream_key: &'a str,
    observed_at: Timestamp,
    payload: &'a serde_json::value::RawValue,
}

#[derive(Clone)]
pub struct ServerClient {
    base_url: Url,
    token_path: Option<PathBuf>,
    token: Result<DeviceToken, DeviceTokenProblem>,
    http: reqwest::Client,
}

impl ServerClient {
    /// Reads the server address from `LIFEFS_SERVER_URL` and the token from the token file.
    ///
    /// # Errors
    ///
    /// When `LIFEFS_SERVER_URL` is not a URL, or the HTTP client cannot start.
    pub fn from_environment() -> anyhow::Result<Self> {
        let text = std::env::var(SERVER_URL_VARIABLE).unwrap_or_else(|_| DEFAULT_BASE_URL.into());
        let base_url = Url::parse(&text)
            .map_err(|error| anyhow::anyhow!("{SERVER_URL_VARIABLE} is not a URL: {error}"))?;
        check_transport(&base_url)?;
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        let token_path = device_token_path();
        Ok(Self {
            base_url,
            token: token_file::read_device_token(token_path.as_deref()),
            token_path,
            http,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    /// The token as read when this client was made, or why there is none.
    ///
    /// # Errors
    ///
    /// The `DeviceTokenProblem` that kept the token from being read.
    pub fn token(&self) -> Result<&DeviceToken, DeviceTokenProblem> {
        self.token.as_ref().map_err(|problem| *problem)
    }

    /// The token file. `None` with no home folder.
    #[must_use]
    pub fn token_path(&self) -> Option<&Path> {
        self.token_path.as_deref()
    }

    fn require_token(&self) -> Result<&DeviceToken, ServerError> {
        self.token().map_err(|problem| match problem {
            DeviceTokenProblem::Exposed => ServerError::TokenFileExposed,
            DeviceTokenProblem::Missing
            | DeviceTokenProblem::Unreadable
            | DeviceTokenProblem::Malformed => ServerError::NoToken,
        })
    }

    pub(crate) fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, ServerError> {
        let token = self.require_token()?;
        let url = self
            .base_url
            .join(path)
            .map_err(|_| ServerError::Status(StatusCode::BAD_REQUEST))?;
        Ok(self.http.request(method, url).bearer_auth(token.reveal()))
    }

    pub(crate) async fn send(
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, ServerError> {
        let response = request.send().await.map_err(ServerError::Transport)?;
        match response.status() {
            status if status.is_success() => Ok(response),
            status => Err(status_error(status)),
        }
    }

    /// `GET /health`: `Ok` when the server is lifefs, knows the token and reaches its database.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn health(&self) -> Result<(), ServerError> {
        Self::send(self.request(reqwest::Method::GET, "/health")?).await?;
        Ok(())
    }

    /// # Errors
    ///
    /// `ServerError` when the server cannot answer. Callers that guard an install treat any
    /// error as "a call may be live".
    pub async fn live_calls(&self) -> Result<Vec<LiveCall>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/calls/live")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn recent_notes(&self, limit: u8) -> Result<Vec<RecentNote>, ServerError> {
        let request = self.request(
            reqwest::Method::GET,
            &format!("/calls/recent?limit={RECENT_CALL_WINDOW}"),
        )?;
        let calls: Vec<RecentCallReply> = Self::send(request)
            .await?
            .json()
            .await
            .map_err(ServerError::Reply)?;
        Ok(calls
            .into_iter()
            .filter_map(RecentCallReply::into_note)
            .take(usize::from(limit))
            .collect())
    }

    /// Failed jobs, up to 200, the most recently changed first.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn failed_jobs(&self) -> Result<Vec<FailedJob>, ServerError> {
        let request = self.request(reqwest::Method::GET, "/jobs?state=failed&limit=200")?;
        Self::send(request)
            .await?
            .json()
            .await
            .map_err(ServerError::Reply)
    }

    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn sources_health(&self) -> Result<Vec<SourceHealth>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/sources/health")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    /// `PUT /observations/{source}/{external_id}`. The body is sent byte for byte.
    ///
    /// # Errors
    ///
    /// `ServerError` for every answer that is not about the row's own bytes: a transport
    /// failure, a refused token, a missing route or a server fault. The drainer decides what each
    /// means for the row.
    pub async fn put_observation(
        &self,
        upload: &lifefs_outbox::PendingUpload,
    ) -> Result<UploadOutcome, ServerError> {
        let mut url = self.base_url.clone();
        url.path_segments_mut()
            .map_err(|()| ServerError::Status(StatusCode::BAD_REQUEST))?
            .clear()
            .extend(["observations", upload.source.as_str(), &upload.external_id]);
        // `RawValue` sends the payload bytes as stored, so a retry is byte-identical.
        // A payload that is not JSON never will be; it is refused here like a 422.
        let Ok(payload) = serde_json::value::RawValue::from_string(upload.body.clone()) else {
            return Ok(UploadOutcome::Refused(RowFault::Invalid));
        };
        let Ok(body) = serde_json::to_string(&ObservationBody {
            stream_key: &upload.stream_key,
            observed_at: upload.observed_at,
            payload: &payload,
        }) else {
            return Ok(UploadOutcome::Refused(RowFault::Invalid));
        };
        let token = self.require_token()?;
        let request = self
            .http
            .put(url)
            .bearer_auth(token.reveal())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        let response = request.send().await.map_err(ServerError::Transport)?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(UploadOutcome::Stored),
            StatusCode::CONFLICT => Ok(UploadOutcome::Refused(RowFault::Conflict)),
            StatusCode::PAYLOAD_TOO_LARGE => Ok(UploadOutcome::Refused(RowFault::TooLarge)),
            // Only the server's own body says the row is invalid. A 422 or 400 from a proxy or
            // another service is a setup fault, which pauses the drainer and keeps every row.
            StatusCode::UNPROCESSABLE_ENTITY => {
                match response.json::<ErrorReply>().await.map(|reply| reply.code) {
                    Ok(ReplyCode::InvalidParams) => Ok(UploadOutcome::Refused(RowFault::Invalid)),
                    Ok(ReplyCode::NotFound | ReplyCode::Other) | Err(_) => {
                        Err(status_error(StatusCode::UNPROCESSABLE_ENTITY))
                    }
                }
            }
            status => Err(status_error(status)),
        }
    }
}

fn status_error(status: StatusCode) -> ServerError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ServerError::Refused(status),
        status => ServerError::Status(status),
    }
}

/// The bearer token must not cross a network in clear text, so plain `http` is for this Mac only.
fn check_transport(base_url: &Url) -> anyhow::Result<()> {
    let is_loopback = match base_url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    match base_url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback => Ok(()),
        "http" => anyhow::bail!(
            "{SERVER_URL_VARIABLE} must use https for a host other than this Mac (127.0.0.1, ::1 or localhost); the device token would cross the network in clear text"
        ),
        other => anyhow::bail!(
            "{SERVER_URL_VARIABLE} has scheme {other:?}; valid options: https, or http to 127.0.0.1, ::1 or localhost"
        ),
    }
}
