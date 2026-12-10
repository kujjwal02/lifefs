//! Deepgram's prerecorded API through the lifefs server: one `POST <server>/stt/deepgram` per Ogg
//! Opus file. The server holds the Deepgram key, adds it, and passes Deepgram's reply through.
//! The query is Deepgram's own:
//! <https://developers.deepgram.com/reference/speech-to-text/listen-pre-recorded>

use std::time::Duration;

use lifefs_core::UPSTREAM_HEADER;
use serde::Deserialize;
use url::Url;

use lifefs_device_token::DeviceTokenFile;

use lifefs_device_token::DeviceTokenProblem;

use crate::{EncodedAudio, SpeechToText, SttError, SttProvider};

mod listen_reply;

pub(crate) use listen_reply::{read_tagged_words, read_utterances};

/// The proxy route's path under the server URL.
const PROXY_PATH: [&str; 2] = ["stt", "deepgram"];

/// Covers Deepgram's processing and the reply. The upload's share comes on top, from the size.
const BASE_TIMEOUT: Duration = Duration::from_secs(60);
/// The slowest uplink the timeout allows for: a weak mobile link still moves this much.
const MIN_UPLOAD_BYTES_PER_S: u64 = 20_000;
/// A link that cannot open a connection in this time cannot carry an upload either.
const REACHABLE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Names the audio format in the request keys, so a change of encoding asks again.
const ENCODING_KEY: &str = "encoding=ogg-opus-24k";

/// The model asked for when the settings name none.
pub const DEEPGRAM_DEFAULT_MODEL: &str = "nova-3";
/// The language that tags each word with the language it was heard in (decision 120). It covers
/// Hindi-English code-switching, and a new client asks in it until `in_language` sets a call's
/// language.
pub const DEEPGRAM_MULTI_LANGUAGE: &str = "multi";

/// The longest budget wait taken from a reply: the byte budget refills in a day.
const MAX_RETRY_AFTER_S: u64 = 24 * 60 * 60;

/// Deepgram, reached through the lifefs server's proxy route. The Deepgram key never leaves the
/// server.
#[derive(Clone)]
pub struct DeepgramProxy {
    client: reqwest::blocking::Client,
    /// `<server>/stt/deepgram`.
    listen_url: Url,
    device_token: DeviceTokenFile,
    model: String,
    language: String,
}

// A stray `{:?}` in a log line must not print the token.
impl std::fmt::Debug for DeepgramProxy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeepgramProxy")
            .field("model", &self.model)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl DeepgramProxy {
    /// A proxy client for the lifefs server at `server`, asking `model` in `language`. The
    /// token file is read before each request, so a device paired again sends its new token.
    /// `DEEPGRAM_DEFAULT_MODEL` and `DEEPGRAM_MULTI_LANGUAGE` name the defaults.
    ///
    /// # Errors
    ///
    /// Returns `SttError::Network` when `server` cannot carry a path or the HTTP client cannot be
    /// built.
    pub fn new(
        server: Url,
        device_token: DeviceTokenFile,
        model: String,
        language: String,
    ) -> Result<Self, SttError> {
        let mut listen_url = server;
        listen_url
            .path_segments_mut()
            .map_err(|()| SttError::Network {
                provider: "deepgram".to_owned(),
                detail: "the server URL cannot carry a path".to_owned(),
            })?
            .pop_if_empty()
            .extend(PROXY_PATH);
        // No client-wide timeout: each request sets its own from the size of its audio.
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(None)
            .build()
            .map_err(|error| SttError::Network {
                provider: "deepgram".to_owned(),
                detail: format!("could not build the HTTP client: {error}"),
            })?;
        Ok(Self {
            client,
            listen_url,
            device_token,
            model,
            language,
        })
    }

    /// The same client asking in `language`, a Deepgram language code.
    #[must_use]
    pub fn in_language(&self, language: &str) -> Self {
        Self {
            language: language.to_owned(),
            ..self.clone()
        }
    }

    /// The query, in a fixed order, so it doubles as the saved reply's request key.
    fn transcribe_query<'a>(&'a self, language: &'a str) -> Vec<(&'static str, &'a str)> {
        // No line carries a speaker number, so no stem asks Deepgram to separate speakers.
        vec![
            ("model", self.model.as_str()),
            ("language", language),
            ("smart_format", "true"),
            ("utterances", "true"),
            // Calls carry client data, so Deepgram keeps none of it to train on.
            ("mip_opt_out", "true"),
        ]
    }

    fn send(
        &self,
        audio: &EncodedAudio,
        query: &[(&'static str, &str)],
    ) -> Result<serde_json::Value, SttError> {
        let limit = request_timeout(audio.bytes.len());
        let token = self.device_token.read().map_err(token_problem)?;
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {}", token.reveal()))
                .map_err(|_| token_problem(DeviceTokenProblem::Malformed))?;
        // Kept out of reqwest's debug output and any HTTP/2 header table.
        authorization.set_sensitive(true);
        let mut listen_url = self.listen_url.clone();
        listen_url.query_pairs_mut().extend_pairs(query);
        let response = self
            .client
            .post(listen_url)
            .timeout(limit)
            .header(reqwest::header::AUTHORIZATION, authorization)
            .header(reqwest::header::CONTENT_TYPE, "audio/ogg")
            .body(audio.bytes.clone())
            .send()
            .map_err(|error| self.request_failure(error, limit))?;
        let status = response.status();
        let answered_by = if response.headers().contains_key(UPSTREAM_HEADER) {
            Answerer::Deepgram
        } else {
            Answerer::Server {
                retry_after_s: retry_after_s(response.headers()),
            }
        };
        let body = response
            .text()
            .map_err(|error| self.request_failure(error, limit))?;
        if !status.is_success() {
            return Err(self.failure(answered_by, status, &body));
        }
        serde_json::from_str(&body).map_err(|error| SttError::UnreadableReply {
            provider: self.label(),
            detail: crate::json_error_place(&error),
        })
    }

    fn request_failure(&self, error: reqwest::Error, limit: Duration) -> SttError {
        if error.is_timeout() {
            SttError::Timeout {
                provider: self.label(),
                limit_s: limit.as_secs(),
            }
        } else {
            // The URL holds no token, but its query is noise in the job store.
            SttError::Network {
                provider: self.label(),
                detail: error.without_url().to_string(),
            }
        }
    }

    fn failure(&self, answered_by: Answerer, status: reqwest::StatusCode, body: &str) -> SttError {
        let provider = self.label();
        let status_only = format!("HTTP {}", status.as_u16());
        match answered_by {
            // The server's own refusal. Its body is the server's error JSON, which names no
            // Deepgram field, so the status alone is kept.
            Answerer::Server { retry_after_s } => match (status.as_u16(), retry_after_s) {
                (code @ (401 | 403), _) => SttError::DeviceTokenRefused { status: code },
                // The proxy route's answer when the server has no Deepgram key.
                (409, _) => SttError::ProviderKeyNotSet { provider },
                // The proxy route's answer while `transcription.provider` is `local`.
                (412, _) => SttError::ProviderTurnedOff { provider },
                // The proxy route's answer to a device over its request rate or byte budget. It
                // always names the wait; a 429 without one came from a proxy in front.
                (429, Some(retry_after_s)) => SttError::OverBudget {
                    retry_after_s: retry_after_s.min(MAX_RETRY_AFTER_S),
                },
                (408 | 429 | 500..=599, _) => SttError::ServerError {
                    provider,
                    detail: status_only,
                },
                (_, _) => SttError::RequestRejected {
                    provider,
                    detail: status_only,
                },
            },
            Answerer::Deepgram => deepgram_failure(provider, status.as_u16(), status_only, body),
        }
    }
}

/// Who sent a failed reply: the lifefs server, or Deepgram through it.
#[derive(Debug, Clone, Copy)]
enum Answerer {
    /// `retry_after_s` is the server's `Retry-After`, read before the body.
    Server {
        retry_after_s: Option<u64>,
    },
    Deepgram,
}

/// The wait in seconds a server refusal names in `Retry-After`, when it names one.
fn retry_after_s(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
}

fn token_problem(problem: DeviceTokenProblem) -> SttError {
    SttError::DeviceToken { problem }
}

/// A failure Deepgram answered. Only Deepgram's own error fields are kept: the job store keeps
/// this text.
fn deepgram_failure(provider: String, status: u16, status_only: String, body: &str) -> SttError {
    let detail = match serde_json::from_str::<ErrorReply>(body) {
        Ok(ErrorReply {
            err_code: Some(err_code),
            err_msg,
        }) => format!("{status_only} {err_code}: {}", err_msg.unwrap_or_default()),
        Ok(ErrorReply {
            err_code: None,
            err_msg: Some(err_msg),
        }) => format!("{status_only}: {err_msg}"),
        Ok(ErrorReply {
            err_code: None,
            err_msg: None,
        })
        | Err(_) => status_only,
    };
    match status {
        code @ (401 | 403) => SttError::ProviderKeyRefused {
            provider,
            status: code,
        },
        402 => SttError::OutOfCredit { provider },
        429 => SttError::RateLimited { provider },
        // 504 is Deepgram giving up on its own processing time; 408 a slow upload.
        408 | 500..=599 => SttError::ServerError { provider, detail },
        _ => SttError::RequestRejected { provider, detail },
    }
}

/// 60 s plus the upload at the slowest uplink allowed for.
fn request_timeout(audio_bytes: usize) -> Duration {
    let audio_bytes = u64::try_from(audio_bytes).unwrap_or(u64::MAX);
    BASE_TIMEOUT + Duration::from_secs(audio_bytes.div_ceil(MIN_UPLOAD_BYTES_PER_S))
}

fn key_of(query: &[(&'static str, &str)]) -> String {
    let query = query
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    format!("deepgram?{query}&{ENCODING_KEY}")
}

#[derive(Deserialize)]
struct ErrorReply {
    err_code: Option<String>,
    err_msg: Option<String>,
}

impl SpeechToText for DeepgramProxy {
    fn kind(&self) -> SttProvider {
        SttProvider::Deepgram
    }

    fn label(&self) -> String {
        format!("deepgram/{}", self.model)
    }

    fn encode(&self, samples: &[i16]) -> Result<EncodedAudio, SttError> {
        crate::ogg_opus::encode(samples)
    }

    fn request_key(&self) -> String {
        key_of(&self.transcribe_query(&self.language))
    }

    fn check_reachable(&self) -> Result<(), SttError> {
        let network_failure = |detail: String| SttError::Network {
            provider: self.label(),
            detail,
        };
        let addresses = self
            .listen_url
            .socket_addrs(|| None)
            .map_err(|error| network_failure(format!("could not resolve the server: {error}")))?;
        let mut last_error = None;
        for address in addresses {
            match std::net::TcpStream::connect_timeout(&address, REACHABLE_TIMEOUT) {
                Ok(_) => return Ok(()),
                Err(error) => last_error = Some(error),
            }
        }
        Err(network_failure(match last_error {
            Some(error) => format!("the server takes no connection: {error}"),
            None => "the server name has no address".to_owned(),
        }))
    }

    fn transcribe(&self, audio: &EncodedAudio) -> Result<serde_json::Value, SttError> {
        self.send(audio, &self.transcribe_query(&self.language))
    }
}
