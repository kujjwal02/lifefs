//! The Rust side's client for the lifefs server: the routes the background tasks need (the
//! updater's live-call check, the note watcher, the tray menu and the outbox drainer). The
//! webview has its own client from `@lifefs/api-client`.
//!
//! The pause routes are not on the server yet. Last notes come from `GET /calls/recent`.

use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, JobKind, SourceKind};
use reqwest::StatusCode;
use serde::Deserialize;
use url::Url;

use crate::device_token::DeviceToken;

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
    #[error("no device token in the Keychain")]
    NoToken,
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
    /// The capture session linked to the call last. The tray's Stop relays to it.
    pub session_id: String,
    pub observation_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveCallStatus {
    Detected { last_heard_at: Timestamp },
    Recording { last_heard_at: Timestamp },
    Paused { last_heard_at: Timestamp },
}

/// Calls asked for so that open calls and calls with no note yet leave enough rows.
const RECENT_CALL_WINDOW: u8 = 20;

/// One item of `GET /calls/recent`. The nested call holds more fields than the tray reads.
#[derive(Debug, Deserialize)]
struct RecentCallReply {
    call: RecentCallInfo,
    meeting_id: Option<String>,
    note: NoteWord,
    note_path: Option<String>,
    failed_job_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RecentCallInfo {
    title: Option<String>,
    status: RecentCallStatus,
    updated_at: Timestamp,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum RecentCallStatus {
    Detected,
    Recording,
    Paused,
    Ended { ended_at: Timestamp },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NoteWord {
    CallOpen,
    WritingNote,
    NoteReady,
    TooShort,
    SummaryFailed,
    NoteFailed,
}

impl RecentCallReply {
    /// `None` for an open call, or a state whose file or job the server did not name.
    fn into_note(self) -> Option<RecentNote> {
        let meeting_id = self.meeting_id?;
        let path = self.note_path;
        let job_id = self.failed_job_id.map(|job| job.to_string());
        let note = match self.note {
            NoteWord::CallOpen => return None,
            NoteWord::WritingNote => NoteState::Writing,
            NoteWord::TooShort => NoteState::TooShort,
            NoteWord::NoteReady => NoteState::Ready { path: path? },
            NoteWord::SummaryFailed => NoteState::SummaryFailed {
                path: path?,
                job_id: job_id?,
            },
            NoteWord::NoteFailed => NoteState::NoteFailed { job_id: job_id? },
        };
        let ended_at = match self.call.status {
            RecentCallStatus::Ended { ended_at } => ended_at,
            RecentCallStatus::Detected | RecentCallStatus::Recording | RecentCallStatus::Paused => {
                self.call.updated_at
            }
        };
        Some(RecentNote {
            meeting_id,
            title: self.call.title.unwrap_or_else(|| "Untitled call".to_owned()),
            ended_at,
            note,
        })
    }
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
/// failed note has none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoteState {
    Ready { path: String },
    Writing,
    TooShort,
    SummaryFailed { path: String, job_id: String },
    NoteFailed { job_id: String },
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
    Refused(Refusal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Other bytes are stored under the key.
    Conflict,
    /// The key or body is invalid.
    Invalid,
    /// Another 4xx the same bytes will always get, such as 400, 404 or 413. Sending the row
    /// again would block every row behind it.
    Unaccepted,
}

impl Refusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::Invalid => "invalid",
            Self::Unaccepted => "unaccepted",
        }
    }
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
    token: Option<DeviceToken>,
    http: reqwest::Client,
}

impl ServerClient {
    /// Reads the server address from `LIFEFS_SERVER_URL` and the token from the Keychain.
    ///
    /// # Errors
    ///
    /// When `LIFEFS_SERVER_URL` is not a URL, or the HTTP client cannot start.
    pub fn from_environment() -> anyhow::Result<Self> {
        let text = std::env::var(SERVER_URL_VARIABLE).unwrap_or_else(|_| DEFAULT_BASE_URL.into());
        let base_url = Url::parse(&text)
            .map_err(|error| anyhow::anyhow!("{SERVER_URL_VARIABLE} is not a URL: {error}"))?;
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self {
            base_url,
            token: DeviceToken::read(),
            http,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    #[must_use]
    pub fn token(&self) -> Option<&DeviceToken> {
        self.token.as_ref()
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, ServerError> {
        let token = self.token.as_ref().ok_or(ServerError::NoToken)?;
        let url = self
            .base_url
            .join(path)
            .map_err(|_| ServerError::Status(StatusCode::BAD_REQUEST))?;
        Ok(self.http.request(method, url).bearer_auth(token.reveal()))
    }

    async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, ServerError> {
        let response = request.send().await.map_err(ServerError::Transport)?;
        match response.status() {
            status if status.is_success() => Ok(response),
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                Err(ServerError::Refused(status))
            }
            status => Err(ServerError::Status(status)),
        }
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

    /// Pauses or resumes one source.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn set_source_paused(
        &self,
        source: SourceKind,
        is_paused: bool,
    ) -> Result<(), ServerError> {
        let verb = if is_paused { "pause" } else { "resume" };
        let path = format!("/sources/{}/{verb}", source.as_str());
        Self::send(self.request(reqwest::Method::POST, &path)?).await?;
        Ok(())
    }

    /// `PUT /observations/{source}/{external_id}`. The body is sent byte for byte.
    ///
    /// # Errors
    ///
    /// `ServerError` for a transport failure, a refused token or a server fault: the row goes
    /// back to `Pending`.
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
            return Ok(UploadOutcome::Refused(Refusal::Invalid));
        };
        let Ok(body) = serde_json::to_string(&ObservationBody {
            stream_key: &upload.stream_key,
            observed_at: upload.observed_at,
            payload: &payload,
        }) else {
            return Ok(UploadOutcome::Refused(Refusal::Invalid));
        };
        let token = self.token.as_ref().ok_or(ServerError::NoToken)?;
        let request = self
            .http
            .put(url)
            .bearer_auth(token.reveal())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        let response = request.send().await.map_err(ServerError::Transport)?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(UploadOutcome::Stored),
            StatusCode::CONFLICT => Ok(UploadOutcome::Refused(Refusal::Conflict)),
            StatusCode::UNPROCESSABLE_ENTITY => Ok(UploadOutcome::Refused(Refusal::Invalid)),
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                Err(ServerError::Refused(status))
            }
            // A timeout or rate limit passes; any other 4xx is final for these bytes.
            status @ (StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS) => {
                Err(ServerError::Status(status))
            }
            status if status.is_client_error() => Ok(UploadOutcome::Refused(Refusal::Unaccepted)),
            status => Err(ServerError::Status(status)),
        }
    }
}
