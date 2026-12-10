//! Speech-to-text of stretches of a 16 kHz mono stem through one `SpeechToText` trait. Deepgram
//! is reached through the lifefs server, which holds its key. The local Parakeet model implements
//! the trait in `lifefs-stt-local`.
//!
//! Audio goes out as Ogg Opus, a tenth of the WAV's size. A provider returns its reply as it
//! came, so the caller can save it and read it again later with no second request.

mod deepgram;
pub mod ogg_opus;
mod reply_cache;
mod silence_cut;

pub use lifefs_core::SttProvider;
use serde::{Deserialize, Serialize};

pub use crate::deepgram::{DEEPGRAM_DEFAULT_MODEL, DEEPGRAM_MULTI_LANGUAGE, DeepgramProxy};
pub use crate::ogg_opus::EncodedAudio;
pub use crate::reply_cache::{ReplyCache, ReplyCacheError, ReplyCacheKey, samples_sha256};
pub use crate::silence_cut::SilenceCut;

/// Reads the utterances from a reply `provider` sent, now or in an earlier run. Needs no token,
/// so a saved reply reads after the settings change.
///
/// # Errors
///
/// Returns `SttError::UnreadableReply` when the reply lacks what the provider always sends.
pub fn read_utterances(
    provider: SttProvider,
    reply: &serde_json::Value,
) -> Result<Vec<Utterance>, SttError> {
    match provider {
        SttProvider::Deepgram => deepgram::read_utterances(reply),
        SttProvider::Parakeet => LocalReply::read(reply).map(|reply| reply.utterances),
    }
}

/// Where and why a reply failed to parse: serde's category, line and column. serde's own message
/// quotes the value it rejected, and in a transcript reply that value is a spoken word.
pub(crate) fn json_error_place(error: &serde_json::Error) -> String {
    format!(
        "{:?} error at line {} column {}",
        error.classify(),
        error.line(),
        error.column()
    )
}

/// The reply of a model on this Mac: its utterances as they are, so the reply saves and reads
/// like a remote provider's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalReply {
    /// The stretches the voice activity detector marked as speech, with its padding, in order.
    /// Empty means it found none, whatever the loudness.
    pub speech_spans: Vec<SpeechSpan>,
    pub utterances: Vec<Utterance>,
}

/// One stretch of speech the voice activity detector found, in milliseconds from the first
/// sample of the audio it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechSpan {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl LocalReply {
    /// The reply as `SpeechToText::transcribe` returns it; `read_utterances` reads it back.
    #[must_use]
    pub fn into_json(self) -> serde_json::Value {
        serde_json::json!({ "speech_spans": self.speech_spans, "utterances": self.utterances })
    }

    /// Whether the voice activity detector found any speech.
    #[must_use]
    pub fn has_speech(&self) -> bool {
        !self.speech_spans.is_empty()
    }

    /// Reads a reply `into_json` made, now or in an earlier run.
    ///
    /// # Errors
    ///
    /// Returns `SttError::UnreadableReply` when the reply lacks a field.
    pub fn read(reply: &serde_json::Value) -> Result<Self, SttError> {
        Self::deserialize(reply).map_err(|error| SttError::UnreadableReply {
            provider: SttProvider::Parakeet.to_string(),
            detail: json_error_place(&error),
        })
    }
}

/// One stretch of speech, with seconds from the start of the audio sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Utterance {
    pub start_s: f64,
    pub end_s: f64,
    /// The provider's speaker number within this request, when it separated speakers.
    pub speaker: Option<u32>,
    pub text: String,
    /// In order. Empty when the provider gave no word timings.
    pub words: Vec<Word>,
}

/// One word of an utterance, with seconds from the start of the audio sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Word {
    pub start_s: f64,
    pub end_s: f64,
    /// As the transcript shows it, with its capitals and punctuation.
    pub text: String,
}

/// One word of a reply asked in Deepgram's `multi`, with seconds from the start of the audio
/// sent and the language Deepgram heard it in, such as `en` or `hi`. No word text: the language
/// check needs only the tag.
#[derive(Debug, Clone)]
pub struct TaggedWord {
    pub start_s: f64,
    pub end_s: f64,
    pub language: String,
}

/// The words of a Deepgram reply asked in `multi`, each with its language tag.
///
/// # Errors
///
/// Returns `SttError::UnreadableReply` when the reply lacks a field or a word lacks its tag.
pub fn read_tagged_words(reply: &serde_json::Value) -> Result<Vec<TaggedWord>, SttError> {
    deepgram::read_tagged_words(reply)
}

/// Whether a failed request can work later, and what the caller does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    /// A dropped or slow network, a rate limit or a provider outage. Try again later.
    Passing,
    /// The lifefs server's budget for this device is spent. The same request works after
    /// `retry_after_s`, and the wait is no fault of the request.
    WaitFor { retry_after_s: u64 },
    /// Only the owner clears it, with `fix`. The same request works once the owner does,
    /// however long that takes.
    AwaitingOwner(OwnerFix),
    /// The provider refused the account or the request. Retries fail the same way.
    Refused,
    /// The audio could not be read or encoded, or the reply could not be read.
    Local,
}

/// What the owner does to clear a failure no retry clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerFix {
    /// The device token is missing, exposed, unreadable or refused: pair the device again.
    PairDevice,
    /// The server holds no Deepgram key, or Deepgram refused it: set a key on the server.
    SetServerKey,
    /// The server's `transcription.provider` is `local`, so its proxy sends nothing to Deepgram:
    /// set the provider to `deepgram`.
    SetDeepgramProvider,
}

#[derive(Debug, thiserror::Error)]
pub enum SttError {
    #[error("{problem}")]
    DeviceToken {
        problem: lifefs_device_token::DeviceTokenProblem,
    },
    /// The lifefs server itself refused the device token: 401 unknown or revoked, 403 a token
    /// whose scopes do not open the route.
    #[error("the lifefs server refused the device token (HTTP {status}); pair the device again")]
    DeviceTokenRefused { status: u16 },
    /// The provider refused the key the server holds.
    #[error("{provider} refused the server's key (HTTP {status}); set a new key on the server")]
    ProviderKeyRefused { provider: String, status: u16 },
    #[error("{provider} refused the request: the account is out of credit (HTTP 402)")]
    OutOfCredit { provider: String },
    #[error("{provider} refused the request ({detail}); check the speech model and language")]
    RequestRejected { provider: String, detail: String },
    #[error("the lifefs server holds no key for {provider} (HTTP 409); set it on the server")]
    ProviderKeyNotSet { provider: String },
    /// The server's `transcription.provider` is `local`, so it sends no audio to {provider}.
    #[error(
        "the lifefs server sends no audio to {provider} (HTTP 412); set transcription.provider to deepgram"
    )]
    ProviderTurnedOff { provider: String },
    #[error("{provider} refused the call: the rate limit is reached")]
    RateLimited { provider: String },
    /// The lifefs server's own request rate or daily byte budget for this device is spent.
    #[error(
        "the lifefs server's speech budget for this device is spent; it opens in {retry_after_s} s"
    )]
    OverBudget { retry_after_s: u64 },
    #[error("{provider} had a server error ({detail})")]
    ServerError { provider: String, detail: String },
    #[error("{provider} gave no reply within {limit_s} s")]
    Timeout { provider: String, limit_s: u64 },
    #[error("{provider} could not be reached: {detail}")]
    Network { provider: String, detail: String },
    #[error("could not read {path}: {source}")]
    ReadStem {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("could not encode the audio as Opus: {detail}")]
    Encode { detail: String },
    #[error("{provider} sent a reply this app cannot read: {detail}")]
    UnreadableReply { provider: String, detail: String },
}

impl SttError {
    #[must_use]
    pub fn class(&self) -> FailureClass {
        match self {
            Self::RateLimited { .. }
            | Self::ServerError { .. }
            | Self::Timeout { .. }
            | Self::Network { .. } => FailureClass::Passing,
            Self::OverBudget { retry_after_s } => FailureClass::WaitFor {
                retry_after_s: *retry_after_s,
            },
            Self::DeviceToken { .. } | Self::DeviceTokenRefused { .. } => {
                FailureClass::AwaitingOwner(OwnerFix::PairDevice)
            }
            Self::ProviderKeyRefused { .. } | Self::ProviderKeyNotSet { .. } => {
                FailureClass::AwaitingOwner(OwnerFix::SetServerKey)
            }
            Self::ProviderTurnedOff { .. } => {
                FailureClass::AwaitingOwner(OwnerFix::SetDeepgramProvider)
            }
            Self::OutOfCredit { .. } | Self::RequestRejected { .. } => FailureClass::Refused,
            Self::ReadStem { .. } | Self::Encode { .. } | Self::UnreadableReply { .. } => {
                FailureClass::Local
            }
        }
    }

    /// The error's variant name in snake case, for a log field. It holds no path or reply text.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::DeviceToken { .. } => "device_token",
            Self::DeviceTokenRefused { .. } => "device_token_refused",
            Self::ProviderKeyRefused { .. } => "provider_key_refused",
            Self::OutOfCredit { .. } => "out_of_credit",
            Self::RequestRejected { .. } => "request_rejected",
            Self::ProviderKeyNotSet { .. } => "provider_key_not_set",
            Self::ProviderTurnedOff { .. } => "provider_turned_off",
            Self::RateLimited { .. } => "rate_limited",
            Self::OverBudget { .. } => "over_budget",
            Self::ServerError { .. } => "server_error",
            Self::Timeout { .. } => "timeout",
            Self::Network { .. } => "network",
            Self::ReadStem { .. } => "read_stem",
            Self::Encode { .. } => "encode",
            Self::UnreadableReply { .. } => "unreadable_reply",
        }
    }
}

/// One speech-to-text service.
pub trait SpeechToText {
    fn kind(&self) -> SttProvider;

    /// `<provider>/<model>`, as the note and the logs name it.
    fn label(&self) -> String;

    /// Encodes a stretch of 16 kHz mono samples the way this provider wants it uploaded.
    ///
    /// # Errors
    ///
    /// Returns `SttError::Encode` when the samples cannot be encoded.
    fn encode(&self, samples: &[i16]) -> Result<EncodedAudio, SttError>;

    /// What a saved transcript reply must have been asked with to be reused: the provider,
    /// model, language, options and the audio encoding.
    fn request_key(&self) -> String;

    /// Whether the provider's host takes a connection, with no request sent and nothing billed.
    /// A request waits for it, so an offline link fails fast as `SttError::Network`. A local
    /// engine needs no network and is always reachable.
    ///
    /// # Errors
    ///
    /// Returns `SttError::Network` naming the provider when no connection opens.
    fn check_reachable(&self) -> Result<(), SttError> {
        Ok(())
    }

    /// Sends one Ogg Opus file of speech and returns the reply as the provider sent it. One
    /// try: the caller decides on retries from `SttError::class`.
    ///
    /// # Errors
    ///
    /// Returns `SttError` naming the provider when no reply came.
    fn transcribe(&self, audio: &EncodedAudio) -> Result<serde_json::Value, SttError>;
}
