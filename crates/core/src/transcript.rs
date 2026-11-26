//! The common transcript format, the same shape whatever produced it. Ported from
//! meeting-capture `crates/sources/src/lib.rs`; field names and serde names are unchanged, so
//! the parity oracle compares transcript JSON byte for byte.

use jiff::{SignedDuration, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{Display, EnumString, IntoStaticStr, VariantArray};

use crate::{ClosedSet, UnknownVariant};

/// One meeting's transcript.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Transcript {
    pub source: TranscriptOrigin,
    pub started_at: Timestamp,
    pub ended_at: Timestamp,
    pub platform: Platform,
    pub meeting_url: Option<String>,
    /// The title the call app showed. The calendar event title wins when one matches.
    pub title: Option<String>,
    pub speaker_naming: SpeakerNaming,
    /// The speaker label the local user's lines carry, when the source can tell.
    pub my_speaker: Option<String>,
    /// The people the call app showed. Empty when the source does not list them.
    pub attendees: Vec<Attendee>,
    pub segments: Vec<Segment>,
    pub chat_messages: Vec<ChatMessage>,
    /// What only a Slack huddle has. `None` for every other source.
    pub slack_huddle: Option<SlackHuddle>,
    /// How long Meet refused captions. `None` for every other source, and for a Meet call
    /// whose captions Meet never refused. Left out of the JSON when `None`, so such a
    /// transcript keeps meeting-capture's shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_refusal: Option<CaptionRefusal>,
}

impl Transcript {
    /// The time the meeting ran.
    #[must_use]
    pub fn duration(&self) -> SignedDuration {
        self.ended_at.duration_since(self.started_at)
    }
}

/// The time Meet reported captions unavailable, and the caption events that still arrived in
/// it. Meet can report captions unavailable while its data channels keep sending them, so the
/// refusal alone does not mean the captions failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CaptionRefusal {
    pub refused_ms: u64,
    pub caption_event_count: u32,
}

/// A participant as the call app showed them.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Attendee {
    pub name: String,
    pub is_self: bool,
    /// The call app's id for the person, such as a Slack user id.
    pub platform_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SlackHuddle {
    pub workspace: String,
    /// A channel name, or the other people's names in a DM.
    pub channel: String,
    pub slack_version: String,
    /// The layout profile that read the huddle window, or "none".
    pub layout_profile: String,
    /// The worst health the watcher reported during the huddle.
    pub health: HuddleHealth,
    /// The caption language Slack showed, such as "English (US)".
    pub language: Option<String>,
}

/// What produced a transcript. meeting-capture called this `Source`; lifefs keeps that name
/// for the source trait. The note front matter prints [`TranscriptOrigin::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum TranscriptOrigin {
    Recorder,
    MeetApi,
    AudioFile,
    SlackHuddle,
    /// The Meet Chrome extension.
    MeetExtension,
}

impl ClosedSet for TranscriptOrigin {
    const FIELD: &'static str = "transcript_source";
}

/// The call app a meeting ran in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum Platform {
    Meet,
    Teams,
    Zoom,
    Slack,
    Other,
}

impl ClosedSet for Platform {
    const FIELD: &'static str = "platform";
}

/// How segment speakers are named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum SpeakerNaming {
    /// Each segment carries the participant's display name.
    Real,
    /// Two stems: the local user and everyone else.
    MeVsThem,
    /// Anonymous speaker labels from diarization.
    Diarized,
}

impl ClosedSet for SpeakerNaming {
    const FIELD: &'static str = "speaker_naming";
}

/// How well the watcher could read a huddle, worst last. From meeting-capture
/// `slack_huddle.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(JsonSchema, EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "kebab-case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum HuddleHealth {
    /// Caption rows and tiles found by a layout profile tested on this Slack version.
    Healthy,
    /// A layout profile matched, but it was not tested on this Slack version.
    Untested,
    /// Only part was found: the overlay without the panel, the panel by structure alone, or
    /// no tiles.
    Degraded,
    /// The huddle window has no captions.
    CaptionsOff,
    /// No layout profile could read the huddle window.
    Broken,
}

impl ClosedSet for HuddleHealth {
    const FIELD: &'static str = "huddle_health";
}

impl HuddleHealth {
    /// Whether the note may miss lines or names, so the user should hear about it.
    #[must_use]
    pub fn is_warning(self) -> bool {
        match self {
            HuddleHealth::Healthy | HuddleHealth::Untested => false,
            HuddleHealth::Degraded | HuddleHealth::CaptionsOff | HuddleHealth::Broken => true,
        }
    }
}

/// One spoken line. Seconds are offsets from [`Transcript::started_at`].
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Segment {
    pub start_s: f64,
    pub end_s: f64,
    pub speaker: String,
    pub text: String,
    /// The speaker number the call's speaker separation gave a remote speech line, as in
    /// [`crate::SpeakerTurn::speaker`]. `None` for a caption line, a mic line, and a remote line
    /// no speaker turn covers. Left out of the JSON when `None`, so a transcript with no speech
    /// lines keeps meeting-capture's shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_number: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChatMessage {
    pub sent_at: Timestamp,
    pub sender: String,
    pub text: String,
}

/// The caption check's reading of a sample of a call's captions (decision 122). The model
/// answers with it, the store keeps it, and the transcribe merge reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[derive(EnumString, IntoStaticStr, Display, VariantArray)]
#[strum(serialize_all = "snake_case")]
#[strum(parse_err_ty = UnknownVariant, parse_err_fn = UnknownVariant::of::<Self>)]
pub enum CaptionVerdict {
    /// Sensible English speech, with the usual fillers and small recognition errors.
    Coherent,
    /// Many lines are English words that make no sense together.
    Garbled,
    /// Most lines are in a language other than English.
    OtherLanguage,
}

impl ClosedSet for CaptionVerdict {
    const FIELD: &'static str = "caption_verdict";
}

impl CaptionVerdict {
    /// Whether the transcript merge reads this verdict differently from no verdict: `garbled`
    /// and `other_language` send windows to speech, `coherent` keeps the captions as they are.
    #[must_use]
    pub const fn changes_merge(self) -> bool {
        match self {
            Self::Garbled | Self::OtherLanguage => true,
            Self::Coherent => false,
        }
    }
}
