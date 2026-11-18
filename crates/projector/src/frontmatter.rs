//! The note's YAML frontmatter and the keys and tags the app owns.

use jiff::Timestamp;
use lifefs_core::{ClosedSet as _, MeetingId, Transcript};
use serde::Serialize;

use crate::error::ProjectorError;
use crate::model::{Extraction, FallbackReason, NoteModel, TranscriptionSource};
use crate::views::{attendees, duration_min, invited, note_title};

const NEEDS_EXTRACTION_TAG: &str = "status/needs-extraction";
const SLACK_HUDDLE_TAG: &str = "topic/slack-huddle";
const CAPTIONS_DEGRADED_TAG: &str = "status/captions-degraded";

/// The frontmatter keys the app writes. On a rerun these are rewritten; any other key stays. The
/// first 23 are meeting-capture's. `lifefs_id` carries the lifefs id next to an imported note's
/// mc `meeting_id`, and `status` marks a partial note (decision 18).
pub(crate) const APP_KEYS: [&str; 25] = [
    "title",
    "date",
    "created",
    "updated",
    "tags",
    "source",
    "meeting_url",
    "meeting_id",
    "attendees",
    "invited",
    "extraction",
    "transcription",
    "transcription_provider",
    "transcription_reason",
    "transcription_minutes",
    "transcription_error",
    "slack_workspace",
    "slack_channel",
    "slack_attendees",
    "duration_min",
    "language",
    "captions",
    "slack_version",
    "lifefs_id",
    "status",
];

/// Tags the app adds or removes. Other tags in `tags` are the user's and stay.
pub(crate) const APP_TAGS: [&str; 6] = [
    "area/meetings",
    "topic/transcript",
    "status/active",
    NEEDS_EXTRACTION_TAG,
    SLACK_HUDDLE_TAG,
    CAPTIONS_DEGRADED_TAG,
];

#[derive(Serialize)]
struct Frontmatter<'a> {
    title: &'a str,
    date: String,
    created: String,
    updated: String,
    tags: Vec<&'static str>,
    source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    meeting_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meeting_id: Option<i64>,
    lifefs_id: MeetingId,
    attendees: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    invited: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extraction: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
    /// `captions`, the provider such as `deepgram`, `mixed`, or `pending` while speech-to-text
    /// is owed. Absent when the captions passed every check.
    #[serde(skip_serializing_if = "Option::is_none")]
    transcription: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcription_provider: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcription_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcription_minutes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcription_error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slack_workspace: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slack_channel: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    slack_attendees: Vec<SlackAttendee<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    captions: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slack_version: Option<&'a str>,
}

#[derive(Serialize)]
struct SlackAttendee<'a> {
    id: &'a str,
    name: &'a str,
}

pub(crate) fn yaml(note: &NoteModel, now: Timestamp) -> Result<String, ProjectorError> {
    let transcript = &note.transcript;
    let started_at = transcript.started_at.to_zoned(note.time_zone.clone());
    let huddle = transcript.slack_huddle.as_ref();
    let (transcription, transcription_provider, transcription_reason) =
        transcription_keys(&note.transcription);
    let frontmatter = Frontmatter {
        title: note_title(note),
        date: started_at.strftime("%Y-%m-%d").to_string(),
        created: started_at.strftime("%Y-%m-%d %H:%M").to_string(),
        updated: now
            .to_zoned(note.time_zone.clone())
            .strftime("%Y-%m-%d")
            .to_string(),
        tags: tags_for(note),
        source: transcript.source.as_str(),
        meeting_url: transcript.meeting_url.as_deref(),
        meeting_id: note.legacy_meeting_id,
        lifefs_id: note.meeting_id,
        attendees: attendees(note),
        invited: invited(note),
        extraction: match &note.extraction {
            Extraction::Complete { provider_label, .. } => Some(provider_label),
            Extraction::Partial => None,
        }
        .map(String::as_str),
        status: match note.extraction {
            Extraction::Complete { .. } => None,
            Extraction::Partial => Some("partial"),
        },
        transcription,
        transcription_provider,
        transcription_reason,
        transcription_minutes: speech_minutes(&note.transcription),
        transcription_error: caption_error(&note.transcription),
        slack_workspace: huddle.map(|huddle| huddle.workspace.as_str()),
        slack_channel: huddle.map(|huddle| huddle.channel.as_str()),
        slack_attendees: slack_attendees(transcript),
        duration_min: huddle.map(|_| duration_min(transcript)),
        language: huddle.and_then(|huddle| huddle.language.as_deref()),
        captions: huddle.map(|huddle| huddle.health.as_str()),
        slack_version: huddle.map(|huddle| huddle.slack_version.as_str()),
    };
    serde_saphyr::to_string(&frontmatter)
        .map_err(|error| ProjectorError::Frontmatter(error.to_string()))
}

fn tags_for(note: &NoteModel) -> Vec<&'static str> {
    let mut tags = vec!["area/meetings", "topic/transcript", "status/active"];
    if let Some(huddle) = &note.transcript.slack_huddle {
        tags.push(SLACK_HUDDLE_TAG);
        if huddle.health.is_warning() {
            tags.push(CAPTIONS_DEGRADED_TAG);
        }
    }
    match note.extraction {
        Extraction::Complete { .. } => {}
        Extraction::Partial => tags.push(NEEDS_EXTRACTION_TAG),
    }
    tags
}

fn slack_attendees(transcript: &Transcript) -> Vec<SlackAttendee<'_>> {
    if transcript.slack_huddle.is_none() {
        return Vec::new();
    }
    transcript
        .attendees
        .iter()
        .filter_map(|attendee| {
            Some(SlackAttendee {
                id: attendee.platform_id.as_deref()?,
                name: &attendee.name,
            })
        })
        .collect()
}

fn speech_minutes(source: &TranscriptionSource) -> Option<f64> {
    match source {
        TranscriptionSource::Speech { speech_min, .. } => Some((speech_min * 10.0).round() / 10.0),
        TranscriptionSource::Captions
        | TranscriptionSource::Pending { .. }
        | TranscriptionSource::CaptionsKept { .. } => None,
    }
}

fn caption_error(source: &TranscriptionSource) -> Option<&str> {
    match source {
        TranscriptionSource::CaptionsKept { error, .. } => Some(error.as_str()),
        TranscriptionSource::Captions
        | TranscriptionSource::Pending { .. }
        | TranscriptionSource::Speech { .. } => None,
    }
}

/// The `transcription`, `transcription_provider` and `transcription_reason` values.
fn transcription_keys(
    source: &TranscriptionSource,
) -> (Option<&str>, Option<&str>, Option<&'static str>) {
    match source {
        TranscriptionSource::Captions => (None, None, None),
        TranscriptionSource::Pending {
            provider_label,
            reason,
        } => (
            Some("pending"),
            Some(provider_label),
            reason.map(reason_name),
        ),
        TranscriptionSource::CaptionsKept {
            provider_label,
            reason,
            ..
        } => (
            Some("captions"),
            Some(provider_label),
            reason.map(reason_name),
        ),
        TranscriptionSource::Speech {
            provider_label,
            provider,
            reason,
            has_caption_lines,
            ..
        } => (
            Some(if *has_caption_lines {
                "mixed"
            } else {
                provider.as_str()
            }),
            Some(provider_label),
            Some(reason_name(*reason)),
        ),
    }
}

pub(crate) fn reason_name(reason: FallbackReason) -> &'static str {
    match reason {
        FallbackReason::Empty => "empty",
        FallbackReason::TooFew => "too-few",
        FallbackReason::Failed => "failed",
        FallbackReason::Sparse => "sparse",
        FallbackReason::OtherLanguage => "other-language",
        FallbackReason::NonEnglishSpeech => "non-english-speech",
        FallbackReason::Garbled => "garbled",
        FallbackReason::Forced => "forced",
    }
}
