//! What the desktop reports about a call's recorded audio: when capture ran, and the words
//! speech-to-text heard in each 5-minute window of each stem. Each [`CallAudioLine`] is the body
//! of one `call-audio` observation, with `stream_key` = the call key and `external_id` =
//! [`CallAudioLine::external_id`].

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{
    CaptureEnd, ClosedSet, GoogleEmail, MediaManifest, PurgeKept, SpeakerTurn, UnknownVariant,
    VoiceEmbedding,
};

mod key;

pub use key::{CallKey, CallKeyError};

/// The length of one transcript window. Window `n` of a capture covers the samples from
/// `n * TRANSCRIPT_WINDOW_MS` up to the next window.
pub const TRANSCRIPT_WINDOW_MS: u32 = 300_000;

/// The name of a call's folder on the Mac, such as `abc-defg-hij-20261119T101500Z`: one path
/// component, never a path. Media links and the player join it to the media folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct CallFolderName(String);

const MAX_CALL_FOLDER_NAME_LEN: usize = 255;

/// A call folder name that is not one path component.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "call_folder {found:?} is not valid: use one folder name of 1 to \
     {MAX_CALL_FOLDER_NAME_LEN} bytes with no '/', no '\\', no control character, and not '.' or '..'"
)]
pub struct CallFolderNameError {
    pub found: String,
}

impl CallFolderName {
    /// # Errors
    /// Returns [`CallFolderNameError`] for an empty or over-long name, `.` or `..`, or a name
    /// with a path separator or a control character.
    pub fn parse(raw: &str) -> Result<Self, CallFolderNameError> {
        let is_one_component = !raw.is_empty()
            && raw.len() <= MAX_CALL_FOLDER_NAME_LEN
            && raw != "."
            && raw != ".."
            && !raw
                .chars()
                .any(|character| matches!(character, '/' | '\\') || character.is_control());
        if !is_one_component {
            return Err(CallFolderNameError {
                found: raw.to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for CallFolderName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// One audio side of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum Stem {
    /// The local microphone.
    Local,
    /// The system audio: everyone else.
    Remote,
}

impl ClosedSet for Stem {
    const FIELD: &'static str = "stem";
}

/// The speech-to-text engine that heard a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SttProvider {
    /// The local model on the Mac.
    Parakeet,
    /// Deepgram through the server proxy, for a window Parakeet left empty.
    Deepgram,
}

impl ClosedSet for SttProvider {
    const FIELD: &'static str = "stt_provider";
}

/// Which language the engine of a window line heard it in (decision 120).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum HeardAs {
    /// The call's set language, on the call's route. A line written before the field existed
    /// reads as this.
    #[default]
    CallLanguage,
    /// The Mac's spoken-language check found the window not English, so Deepgram heard it in
    /// `multi`. Such a line has its own id, beside the window's `call_language` line.
    NotEnglish,
}

impl ClosedSet for HeardAs {
    const FIELD: &'static str = "heard_as";
}

impl HeardAs {
    /// Whether the line was heard in the call's language. A line so heard leaves the field
    /// out of its JSON, so it keeps the bytes and the id an older build sent.
    #[must_use]
    pub const fn is_call_language(&self) -> bool {
        match self {
            Self::CallLanguage => true,
            Self::NotEnglish => false,
        }
    }
}

/// One word with its times, counted in milliseconds from the window's `window_started_at`.
/// `Debug` prints the times and the word's length, never the word, so a `?line` of a
/// [`CallAudioLine`] in a log holds no transcript.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TimedWord {
    pub text: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

/// Hand-written to leave the word out; see [`TimedWord`].
impl std::fmt::Debug for TimedWord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TimedWord")
            .field("text_chars", &self.text.chars().count())
            .field("start_ms", &self.start_ms)
            .field("end_ms", &self.end_ms)
            .finish()
    }
}

/// A stretch of one window's audio, in milliseconds from the window's `window_started_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowSpan {
    pub start_ms: u32,
    pub end_ms: u32,
}

/// What the desktop measured on one window's audio, beside the words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowAudio {
    /// The window's audio length: its sample count at the stem's sample rate. The last window
    /// of a capture segment is shorter than [`TRANSCRIPT_WINDOW_MS`].
    pub length_ms: u32,
    /// The stretches the voice detector marked as speech, in start order.
    pub speech: Vec<WindowSpan>,
}

/// One line the desktop writes to the outbox for source `call-audio`. It is not `Eq`: a
/// `Diarization` line holds voice vectors of `f32`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallAudioLine {
    /// The capture helper started to record the call.
    CaptureStarted { call_key: CallKey, at: Timestamp },
    /// The capture helper stopped for good.
    CaptureEnded { call_key: CallKey, at: Timestamp },
    /// The words of one 5-minute window of one stem. `window` counts the capture's windows
    /// from 0 across segments. `window_started_at` is the wall time of the window's first
    /// sample.
    TranscriptWindow {
        call_key: CallKey,
        stem: Stem,
        window: u32,
        window_started_at: Timestamp,
        provider: SttProvider,
        words: Vec<TimedWord>,
        /// Absent on a line written before the desktop measured the audio. Left out of the JSON
        /// when absent, so such a line keeps its bytes and its id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio: Option<WindowAudio>,
        #[serde(default, skip_serializing_if = "HeardAs::is_call_language")]
        heard_as: HeardAs,
    },
    /// Every window of both stems is written.
    TranscriptsComplete { call_key: CallKey, at: Timestamp },
    /// The finalize job wrote the mixed audio, the video and the manifest.
    MediaFinalized {
        call_key: CallKey,
        at: CaptureEnd,
        manifest: MediaManifest,
        /// Absent on a line written before the desktop sent the folder name.
        #[serde(default)]
        call_folder: Option<CallFolderName>,
    },
    /// The finalize job failed (decision 88). The stems stay in the call folder, and a later
    /// run of the job may still write `MediaFinalized`.
    MediaFinalizeFailed {
        call_key: CallKey,
        at: CaptureEnd,
        call_folder: CallFolderName,
    },
    /// Who spoke when, and one voice vector per speaker, for one capture. `at` is the
    /// capture's end.
    Diarization {
        call_key: CallKey,
        /// The stem the speaker separation ran on. Only the remote stem holds other people, so
        /// the server refuses `local`. A line stored before the field came from the remote stem.
        /// Left out of the JSON when remote, so a line rebuilt from `diarization.json` keeps the
        /// bytes and the id an older build sent.
        #[serde(default = "remote_stem", skip_serializing_if = "is_remote_stem")]
        stem: Stem,
        at: Timestamp,
        turns: Vec<SpeakerTurn>,
        voices: Vec<VoiceEmbedding>,
    },
    /// Drive holds a verified copy of the finalized files in folder `drive_folder_id`. The
    /// store parses the id into a `DriveFileId` at intake; a stored line keeps the text it came
    /// with, so a line with a bad id still reads.
    MediaArchived {
        call_key: CallKey,
        at: CaptureEnd,
        drive_folder_id: String,
        /// The Google account whose Drive holds the copy: the erase, restore and purge check
        /// ask that account's Drive. Absent on a line written before the desktop sent it; the
        /// store migration filled those records with the account that kept recordings then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drive_account: Option<GoogleEmail>,
    },
    /// The desktop deleted the call's local media files at `reported_at`, by the Mac's clock,
    /// the clock of a restore report. Absent on a line written before the desktop sent it.
    MediaPurged {
        call_key: CallKey,
        at: CaptureEnd,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reported_at: Option<Timestamp>,
    },
    /// The desktop kept the local files of a record the server marked due for purge, for
    /// `reason` (decision 79). The next purge pass tries again. `reported_at` is when the pass
    /// ran; the store keeps the newest report.
    MediaPurgeKept {
        call_key: CallKey,
        at: CaptureEnd,
        reported_at: Timestamp,
        reason: PurgeKept,
    },
    /// The files came back from Drive to the call folder at `reported_at`. The retention counts
    /// again from that time.
    MediaRestored {
        call_key: CallKey,
        at: CaptureEnd,
        reported_at: Timestamp,
    },
    /// The desktop erased the call folder and the Drive folder of a purged meeting's media at
    /// `reported_at` (decision 93).
    MediaErased {
        call_key: CallKey,
        at: CaptureEnd,
        reported_at: Timestamp,
    },
}

impl CallAudioLine {
    #[must_use]
    pub fn call_key(&self) -> &CallKey {
        match self {
            Self::CaptureStarted { call_key, .. }
            | Self::CaptureEnded { call_key, .. }
            | Self::TranscriptWindow { call_key, .. }
            | Self::TranscriptsComplete { call_key, .. }
            | Self::MediaFinalized { call_key, .. }
            | Self::MediaFinalizeFailed { call_key, .. }
            | Self::Diarization { call_key, .. }
            | Self::MediaArchived { call_key, .. }
            | Self::MediaPurged { call_key, .. }
            | Self::MediaPurgeKept { call_key, .. }
            | Self::MediaRestored { call_key, .. }
            | Self::MediaErased { call_key, .. } => call_key,
        }
    }

    /// The observation's `external_id`: `<call_key>:<kind>:<stem or ->:<n>`. `n` is a time in
    /// UTC milliseconds: `window_started_at` of a transcript window and `at` of every other
    /// line. A Meet code names every call of a recurring meeting, so a window number would give
    /// two calls one id. A line written twice has one id only when its time is the same both
    /// times: the writer of `TranscriptsComplete` sets `at` to the end of the capture's last
    /// sample, never to the time of writing, and every media line carries that time as a
    /// [`CaptureEnd`]. The store also places a line in a call by this time, so a later time would
    /// tie an archive or a purge of a recurring meeting to the wrong call. A `MediaPurgeKept`,
    /// `MediaRestored`, `MediaErased` or `MediaPurged` line reports what happened at
    /// `reported_at`, and a capture can have many such reports (a restore and a second purge),
    /// so `n` is `<at>-<reported_at>` for those. Both times are needed: one purge pass can report
    /// on two captures of one call key in one millisecond. A `MediaPurged` line written before it
    /// carried `reported_at` keeps its old id.
    #[must_use]
    pub fn external_id(&self) -> String {
        match self {
            Self::CaptureStarted { call_key, at } => {
                format!("{call_key}:capture_started:-:{}", at.as_millisecond())
            }
            Self::CaptureEnded { call_key, at } => {
                format!("{call_key}:capture_ended:-:{}", at.as_millisecond())
            }
            Self::TranscriptWindow {
                call_key,
                stem,
                window_started_at,
                heard_as,
                ..
            } => window_id(call_key, *stem, *window_started_at, *heard_as),
            Self::TranscriptsComplete { call_key, at } => {
                format!("{call_key}:transcripts_complete:-:{}", at.as_millisecond())
            }
            Self::MediaFinalized { call_key, at, .. } => media_id(call_key, "media_finalized", *at),
            Self::MediaFinalizeFailed { call_key, at, .. } => {
                media_id(call_key, "media_finalize_failed", *at)
            }
            Self::Diarization { call_key, at, .. } => {
                format!("{call_key}:diarization:-:{}", at.as_millisecond())
            }
            Self::MediaArchived { call_key, at, .. } => media_id(call_key, "media_archived", *at),
            Self::MediaPurged {
                call_key,
                at,
                reported_at: None,
            } => media_id(call_key, "media_purged", *at),
            Self::MediaPurged {
                call_key,
                at,
                reported_at: Some(reported_at),
            } => report_id(call_key, "media_purged", *at, *reported_at),
            Self::MediaPurgeKept {
                call_key,
                at,
                reported_at,
                ..
            } => report_id(call_key, "media_purge_kept", *at, *reported_at),
            Self::MediaRestored {
                call_key,
                at,
                reported_at,
            } => report_id(call_key, "media_restored", *at, *reported_at),
            Self::MediaErased {
                call_key,
                at,
                reported_at,
            } => report_id(call_key, "media_erased", *at, *reported_at),
        }
    }
}

/// A `TranscriptWindow` line's id. A `not_english` line has its own id, beside the window's
/// `call_language` line, which keeps the id an older build sent.
fn window_id(
    call_key: &CallKey,
    stem: Stem,
    window_started_at: Timestamp,
    heard_as: HeardAs,
) -> String {
    let at_ms = window_started_at.as_millisecond();
    match heard_as {
        HeardAs::CallLanguage => format!("{call_key}:transcript_window:{stem}:{at_ms}"),
        HeardAs::NotEnglish => format!("{call_key}:transcript_window:{stem}:{at_ms}:not_english"),
    }
}

/// The stem of a diarization line stored before the line named one.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes the field by reference"
)]
const fn is_remote_stem(stem: &Stem) -> bool {
    match stem {
        Stem::Remote => true,
        Stem::Local => false,
    }
}

const fn remote_stem() -> Stem {
    Stem::Remote
}

fn media_id(call_key: &CallKey, kind: &str, at: CaptureEnd) -> String {
    format!("{call_key}:{kind}:-:{}", at.timestamp().as_millisecond())
}

fn report_id(call_key: &CallKey, kind: &str, at: CaptureEnd, reported_at: Timestamp) -> String {
    format!(
        "{call_key}:{kind}:-:{}-{}",
        at.timestamp().as_millisecond(),
        reported_at.as_millisecond()
    )
}
