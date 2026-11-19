//! The key of a saved speech-to-text reply: the request options plus the SHA-256 of the samples
//! sent. A rerun with the same options over the same samples reads the saved reply and sends no
//! request.

use sha2::{Digest as _, Sha256};

use crate::ogg_opus::hex_sha256;
use crate::{SpeechToText, StemVoices};

/// What a saved reply must match to be reused.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReplyCacheKey {
    /// `SpeechToText::request_key`: the provider, model, language, options and audio encoding.
    pub request_key: String,
    /// `samples_sha256` of the samples the request carried.
    pub samples_sha256: String,
}

impl ReplyCacheKey {
    /// The key of the reply `provider` gives for `samples` of a stem with `voices`.
    #[must_use]
    pub fn of(provider: &impl SpeechToText, voices: StemVoices, samples: &[i16]) -> Self {
        Self {
            request_key: provider.request_key(voices),
            samples_sha256: samples_sha256(samples),
        }
    }

    /// A file name for the saved reply: the hex SHA-256 of both parts, then `.json`. The request
    /// key holds `?`, `&` and `/`, so it cannot be a file name itself.
    #[must_use]
    pub fn file_name(&self) -> String {
        let joined = format!("{}\n{}", self.request_key, self.samples_sha256);
        format!("{}.json", hex_sha256(joined.as_bytes()))
    }
}

/// SHA-256 of `samples` as little-endian bytes, in hex: what a saved reply records of the audio
/// it answers.
#[must_use]
pub fn samples_sha256(samples: &[i16]) -> String {
    let mut hasher = Sha256::new();
    for sample in samples {
        hasher.update(sample.to_le_bytes());
    }
    hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            use std::fmt::Write as _;
            let _infallible = write!(hex, "{byte:02x}");
            hex
        })
}
