//! The Rust side's client for the lifefs server: the routes the background tasks need (the
//! updater's live-call check, the note watcher, the tray menu and the outbox drainer). The
//! webview has its own client from `@lifefs/api-client`.
//!
//! The tray's poll reads every server row it shows from `GET /tray/summary`, one snapshot.

use std::path::Path;
use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::ClosedSet as _;
use reqwest::StatusCode;
use url::Url;

use lifefs_device_token::{DeviceToken, DeviceTokenProblem};
use lifefs_outbox::RowFault;

use crate::server_replies::{
    ApiError, CallView, ErrorCode, GoogleAccountsView, JobView, SourceHealthView, TraySummaryView,
};

mod notes_settings;
mod recent_calls;
mod remote_tokens;
mod setup_reads;
mod token_file;
pub use remote_tokens::{forget_remote_tokens, holds_both_remote_tokens, store_remote_tokens};
use token_file::{ReadToken, TokenPlace};
pub use token_file::{TokenFile, TokenStore, external_token_dir};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Names a server the app does not run, on another port or behind a tunnel. Unset, the app runs
/// its own server.
pub const SERVER_URL_VARIABLE: &str = "LIFEFS_SERVER_URL";

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("the server could not be reached: {0}")]
    Transport(#[source] reqwest::Error),
    #[error("the server refused the token ({0})")]
    Refused(StatusCode),
    #[error("the server answered {0}")]
    Status(StatusCode),
    #[error("the server's reply did not parse: {0}")]
    Reply(#[source] reqwest::Error),
    #[error("no usable server token: the file is missing, empty, unreadable or malformed")]
    NoToken,
    #[error("a server token file is readable by group or others, or owned by another user")]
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

/// One read of `GET /tray/summary`. The live calls go to `live_calls`, which hands them to the
/// capture as well; the menu rows go to the menu.
#[derive(Debug)]
pub struct TraySummary {
    pub live_calls: Vec<CallView>,
    pub menu: ServerMenuRows,
}

/// The server rows the menu shows beside the live calls, all from the same snapshot.
#[derive(Debug)]
pub struct ServerMenuRows {
    /// The server's `time_zone_in_effect`, unchecked: `shown_zone` checks it.
    pub time_zone_in_effect: String,
    pub recent: RecentCalls,
    pub failed_jobs: Vec<FailedJob>,
    pub waiting_retry_jobs: Vec<JobView>,
    pub sources: Vec<SourceHealthView>,
    pub google: GoogleAccountsView,
}

/// The server's recent calls: the last notes for Recent notes, and each listed call's meeting
/// for Recent calls.
#[derive(Debug, Clone)]
pub struct RecentCalls {
    pub notes: Vec<RecentNote>,
    pub meetings: Vec<CallMeeting>,
}

/// The meeting the server made when a call ended.
#[derive(Debug, Clone)]
pub struct CallMeeting {
    pub call_id: String,
    pub meeting_id: String,
}

/// One of the last notes, newest first.
#[derive(Debug, Clone)]
pub struct RecentNote {
    pub meeting_id: String,
    pub title: String,
    pub note: NoteProgress,
}

/// Where a call's note stands. A failed summary still leaves a note with the transcript; a
/// failed note has none. `Cancelled`: a person cancelled a job, and nothing runs until a retry.
/// `EditsBlockNote`: the owner edited sections the newest render cannot place, so it wrote
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteProgress {
    Ready,
    Writing,
    TooShort,
    SummaryFailed,
    NoteFailed,
    Cancelled,
    EditsBlockNote,
}

/// A job in `failed`, from `GET /jobs?state=failed`.
pub use crate::server_replies::JobView as FailedJob;

/// How the server answered an observation upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadOutcome {
    /// Inserted, or the same bytes were already stored.
    Stored,
    /// Refused for good: sending again cannot help.
    Refused(RowFault),
}

#[derive(serde::Serialize)]
struct ObservationBody<'a> {
    stream_key: &'a str,
    observed_at: Timestamp,
    payload: &'a serde_json::value::RawValue,
}

/// Where the server answers and where its two tokens are. Chosen once at launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress {
    pub base_url: Url,
    pub tokens: TokenStore,
}

#[derive(Clone)]
pub struct ServerClient {
    base_url: Url,
    device: ReadToken,
    main_window: ReadToken,
    http: reqwest::Client,
}

impl ServerClient {
    /// A client for `address`, with both tokens read from their files now.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot start.
    pub fn new(address: &ServerAddress) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self {
            base_url: address.base_url.clone(),
            device: ReadToken::read(TokenFile::Device, &address.tokens),
            main_window: ReadToken::read(TokenFile::MainWindow, &address.tokens),
            http,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    fn read_token(&self, file: TokenFile) -> &ReadToken {
        match file {
            TokenFile::Device => &self.device,
            TokenFile::MainWindow => &self.main_window,
        }
    }

    /// A token as read when this client was made, or why there is none.
    ///
    /// # Errors
    ///
    /// The `DeviceTokenProblem` that kept the token from being read.
    pub fn token(&self, file: TokenFile) -> Result<&DeviceToken, DeviceTokenProblem> {
        self.read_token(file)
            .token
            .as_ref()
            .map_err(|problem| *problem)
    }

    /// The device token's file, for the media purge and the job host that read it themselves.
    /// `None` with no token folder.
    #[must_use]
    pub fn token_path(&self) -> Option<&Path> {
        match &self.read_token(TokenFile::Device).place {
            TokenPlace::File(path) => Some(path),
            TokenPlace::NoFolder => None,
        }
    }

    /// Where `file`'s token is, as the user writes it, for a message.
    #[must_use]
    pub fn shown_token_path(&self, file: TokenFile) -> String {
        self.read_token(file).shown_place(file)
    }

    fn require_token(&self, file: TokenFile) -> Result<&DeviceToken, ServerError> {
        self.token(file).map_err(|problem| match problem {
            DeviceTokenProblem::Exposed => ServerError::TokenFileExposed,
            DeviceTokenProblem::Missing
            | DeviceTokenProblem::Unreadable
            | DeviceTokenProblem::Malformed => ServerError::NoToken,
        })
    }

    /// A request with the device token.
    pub(crate) fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, ServerError> {
        self.request_as(TokenFile::Device, method, path)
    }

    /// A request with the token in `file`.
    pub(crate) fn request_as(
        &self,
        file: TokenFile,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, ServerError> {
        let token = self.require_token(file)?;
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
    pub async fn live_calls(&self) -> Result<Vec<CallView>, ServerError> {
        let response = Self::send(self.request(reqwest::Method::GET, "/calls/live")?).await?;
        response.json().await.map_err(ServerError::Reply)
    }

    /// `GET /tray/summary`, with the last `note_limit` notes kept.
    ///
    /// # Errors
    ///
    /// `ServerError` when the server cannot answer.
    pub async fn tray_summary(&self, note_limit: u8) -> Result<TraySummary, ServerError> {
        let request = self.request(reqwest::Method::GET, "/tray/summary")?;
        let summary: TraySummaryView = Self::send(request)
            .await?
            .json()
            .await
            .map_err(ServerError::Reply)?;
        Ok(TraySummary {
            live_calls: summary.live_calls,
            menu: ServerMenuRows {
                time_zone_in_effect: summary.settings.time_zone_in_effect,
                recent: recent_calls::recent_of(summary.recent_calls, note_limit),
                failed_jobs: summary.failed_jobs,
                waiting_retry_jobs: summary.waiting_retry_jobs,
                sources: summary.sources,
                google: summary.google,
            },
        })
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
        let token = self.require_token(TokenFile::Device)?;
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
                match response.json::<ApiError>().await.map(|reply| reply.code) {
                    Ok(ErrorCode::InvalidParams) => Ok(UploadOutcome::Refused(RowFault::Invalid)),
                    Ok(
                        ErrorCode::Unauthenticated
                        | ErrorCode::Forbidden
                        | ErrorCode::NotFound
                        | ErrorCode::Conflict
                        | ErrorCode::Unavailable
                        | ErrorCode::Timeout
                        | ErrorCode::Cancelled
                        | ErrorCode::Busy
                        | ErrorCode::Internal,
                    )
                    | Err(_) => Err(status_error(StatusCode::UNPROCESSABLE_ENTITY)),
                }
            }
            status => Err(status_error(status)),
        }
    }
}

pub(crate) fn status_error(status: StatusCode) -> ServerError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ServerError::Refused(status),
        status => ServerError::Status(status),
    }
}

/// The address in `LIFEFS_SERVER_URL`. The bearer token must not cross a network in clear text, so
/// the rule is `RemoteServerUrl`'s, the same a remote server chosen in Settings passes.
///
/// # Errors
///
/// When the text breaks that rule; the message names the variable.
pub fn external_url(text: &str) -> anyhow::Result<Url> {
    lifefs_settings::RemoteServerUrl::parse(text)
        .map(|url| url.as_url().clone())
        .map_err(|problem| anyhow::anyhow!("{SERVER_URL_VARIABLE} {problem}"))
}
