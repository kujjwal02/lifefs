//! The manifest the finalize job writes: the files of one finalized call, each with its path in
//! the call folder, its size and its SHA-256.

use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// What one file in a call folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum MediaRole {
    /// The muxed video with the mixed audio.
    CallVideo,
    /// Both stems mixed to one audio file.
    MixedAudio,
    /// The local microphone stem.
    LocalStem,
    /// The system audio stem.
    RemoteStem,
    /// The record the finalize job wrote about its run.
    FinalizeRecord,
    /// One recorded video fragment of a segment.
    VideoFragment,
    /// The audio manifest, `audio.json`: the stems' segments and times.
    AudioManifest,
    /// The video manifest, `video.json`: the video segments and their frame times.
    VideoManifest,
}

impl ClosedSet for MediaRole {
    const FIELD: &'static str = "media_role";
}

const SHA256_HEX_LEN: usize = 64;

/// A SHA-256 as 64 lowercase hex digits. Parsing takes either case and keeps lowercase, so two
/// parsed hashes of the same bytes compare equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct Sha256Hex(String);

/// A text that is not 64 hex digits.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("sha256 {found:?} is not valid: use {SHA256_HEX_LEN} hex digits")]
pub struct Sha256HexError {
    pub found: String,
}

impl Sha256Hex {
    /// # Errors
    /// Returns [`Sha256HexError`] for a text that is not 64 hex digits.
    pub fn parse(raw: &str) -> Result<Self, Sha256HexError> {
        if raw.len() != SHA256_HEX_LEN || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Sha256HexError {
                found: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_ascii_lowercase()))
    }

    /// The digest bytes as lowercase hex.
    #[must_use]
    pub fn of_digest(digest: &[u8; 32]) -> Self {
        Self(
            digest
                .iter()
                .fold(String::with_capacity(SHA256_HEX_LEN), |mut hex, byte| {
                    // Writing to a `String` cannot fail.
                    let _infallible = write!(hex, "{byte:02x}");
                    hex
                }),
        )
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Sha256Hex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

const MAX_MEDIA_PATH_LEN: usize = 1024;

/// A file's path inside its call folder, such as `call.mp4` or `audio/mic-001.wav`: `/`
/// between parts, never absolute, and no part that is empty, `.` or `..`. Such a path cannot
/// name a file outside the call folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct MediaPath(String);

/// A path that could leave the call folder or is no plain relative path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "relative_path {found:?} is not valid: use 1 to {MAX_MEDIA_PATH_LEN} bytes of parts joined by \
     '/', with no empty, '.' or '..' part, no '\\' and no control character"
)]
pub struct MediaPathError {
    pub found: String,
}

impl MediaPath {
    /// # Errors
    /// Returns [`MediaPathError`] for an empty, over-long or absolute path, a path with an
    /// empty, `.` or `..` part, or one with a `\` or a control character.
    pub fn parse(raw: &str) -> Result<Self, MediaPathError> {
        let is_plain = !raw.is_empty()
            && raw.len() <= MAX_MEDIA_PATH_LEN
            && !raw
                .chars()
                .any(|character| character == '\\' || character.is_control())
            && raw
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !is_plain {
            return Err(MediaPathError {
                found: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The folder names under the call folder, outermost first, and the file name.
    /// [`MediaPath::parse`] refused empty, `.` and `..` parts, so no part leaves the call folder.
    #[must_use]
    pub fn parts(&self) -> (Vec<&str>, &str) {
        match self.0.rsplit_once('/') {
            Some((folders, name)) => (folders.split('/').collect(), name),
            None => (Vec::new(), &self.0),
        }
    }
}

impl<'de> Deserialize<'de> for MediaPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// The segment number in a stem file name `NNN-<side>.wav`: three or more digits, then a dash.
/// The stem writer names its files by this rule, and a media link names a segment by it.
/// Segments count from 1, so `000` names none.
#[must_use]
pub fn stem_segment_of(file_name: &str) -> Option<u32> {
    let (prefix, _) = file_name.split_once('-')?;
    let is_number = prefix.len() >= 3 && prefix.bytes().all(|byte| byte.is_ascii_digit());
    let segment: u32 = is_number.then(|| prefix.parse().ok()).flatten()?;
    (segment > 0).then_some(segment)
}

/// One finalized file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MediaFile {
    pub role: MediaRole,
    pub relative_path: MediaPath,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

impl MediaFile {
    /// A stem file's segment, counted from 1; `None` for every other role. Derived, never
    /// stored: the manifest stays the four facts its observation carried.
    #[must_use]
    pub fn segment(&self) -> Option<u32> {
        match self.role {
            MediaRole::LocalStem | MediaRole::RemoteStem => {
                stem_segment_of(self.relative_path.parts().1)
            }
            MediaRole::CallVideo
            | MediaRole::MixedAudio
            | MediaRole::FinalizeRecord
            | MediaRole::VideoFragment
            | MediaRole::AudioManifest
            | MediaRole::VideoManifest => None,
        }
    }
}

/// The source of a call's video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum VideoPresence {
    /// The call has audio only.
    None,
    /// A recording of the call's window.
    Window,
    /// A recording of the Meet browser tab.
    Tab,
}

impl ClosedSet for VideoPresence {
    const FIELD: &'static str = "video_presence";
}

/// The files of one finalized call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MediaManifest {
    pub files: Vec<MediaFile>,
    pub duration_ms: u64,
    pub video: VideoPresence,
}
