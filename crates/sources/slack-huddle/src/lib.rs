//! Parses the stored bodies of one Slack huddle into the common transcript. Each body is one
//! line the huddle watcher wrote. The caller passes the huddle's bodies in stored order, with the
//! `started` line first.

mod line;
mod merge;

use lifefs_core::{Attendee, Platform, SlackHuddle, SpeakerNaming, Transcript, TranscriptOrigin};
use merge::{Collected, collect, merge_overlays, segments};

pub use line::{Channel, HuddleEndCause, HuddleLine, SCHEMA};

/// A body that is not a huddle line, or a huddle that does not start properly.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// `field` is the path inside the body, such as `seen_at`.
    #[error("huddle observation {position} field `{field}` is not valid: {reason}")]
    InvalidBody {
        /// 1-based place in the list the caller passed.
        position: usize,
        field: String,
        reason: String,
    },
    #[error("huddle does not start with a `started` line")]
    NoStartedLine,
    #[error("huddle schema {found} is not supported; this app reads schema {SCHEMA}")]
    Schema { found: u32 },
}

/// Reads each body as a huddle line, in order.
///
/// # Errors
///
/// Returns [`ParseError::InvalidBody`] naming the position and field of the first bad body.
pub fn read_lines<B: AsRef<[u8]>>(bodies: &[B]) -> Result<Vec<HuddleLine>, ParseError> {
    bodies
        .iter()
        .enumerate()
        .map(|(index, body)| {
            read_line(body.as_ref()).map_err(|(field, reason)| ParseError::InvalidBody {
                position: index + 1,
                field,
                reason,
            })
        })
        .collect()
}

fn read_line(body: &[u8]) -> Result<HuddleLine, (String, String)> {
    let line: serde_json::Value =
        serde_json::from_slice(body).map_err(|error| ("(body)".to_owned(), error.to_string()))?;
    let serde_json::Value::Object(mut fields) = line else {
        return Err(("(body)".to_owned(), "expected a JSON object".to_owned()));
    };
    let Some(serde_json::Value::String(event)) = fields.remove("event") else {
        return Err(("event".to_owned(), "missing or not a string".to_owned()));
    };
    serde_path_to_error::deserialize(serde_json::json!({ event: fields }))
        .map_err(|error| (error.path().to_string(), error.inner().to_string()))
}

/// Parses the bodies of one huddle into a transcript.
///
/// # Errors
///
/// Returns `ParseError` for a bad body, a missing `started` line or another schema.
pub fn parse<B: AsRef<[u8]>>(bodies: &[B]) -> Result<Transcript, ParseError> {
    let lines = read_lines(bodies)?;
    let Some(HuddleLine::Started {
        schema,
        seen_at: started_at,
        slack_version,
        layout_profile,
        channel,
        workspace,
        ..
    }) = lines.first().cloned()
    else {
        return Err(ParseError::NoStartedLine);
    };
    if schema != SCHEMA {
        return Err(ParseError::Schema { found: schema });
    }
    let ended_at = lines
        .iter()
        .map(HuddleLine::seen_at)
        .max()
        .unwrap_or(started_at);

    let Collected {
        rows,
        overlays,
        attendees,
        worst_health,
        language,
        later_layout_profile,
        later_channel,
        later_workspace,
    } = collect(&lines);
    let channel = later_channel.or_else(|| channel.into_name());
    let workspace = later_workspace.or(workspace).unwrap_or_default();
    let layout_profile = later_layout_profile.unwrap_or(layout_profile);
    let rows = merge_overlays(rows, overlays);
    let segments = segments(rows, started_at, ended_at);

    let my_speaker = self_name(&attendees);
    let title = huddle_title(channel.as_deref());
    Ok(Transcript {
        source: TranscriptOrigin::SlackHuddle,
        started_at,
        ended_at,
        platform: Platform::Slack,
        meeting_url: None,
        title: Some(title),
        speaker_naming: SpeakerNaming::Real,
        my_speaker,
        attendees,
        segments,
        chat_messages: Vec::new(),
        caption_refusal: None,
        slack_huddle: Some(SlackHuddle {
            workspace,
            channel: channel.unwrap_or_default(),
            slack_version,
            layout_profile,
            health: worst_health,
            language,
        }),
    })
}

fn self_name(attendees: &[Attendee]) -> Option<String> {
    attendees
        .iter()
        .find(|attendee| attendee.is_self)
        .map(|attendee| attendee.name.clone())
}

/// Whether a huddle's `channel` is a DM, which Slack titles with the other people's names.
/// Slack channel names have no spaces.
#[must_use]
pub fn is_dm(channel: &str) -> bool {
    channel.contains(char::is_whitespace)
}

/// The call's title when no `started` line named the huddle's channel.
pub const UNNAMED_HUDDLE_TITLE: &str = "Slack huddle";

/// "Huddle in #team-review" for a channel, "Huddle with <names>" for a DM.
#[must_use]
fn huddle_title(channel: Option<&str>) -> String {
    match channel {
        None => UNNAMED_HUDDLE_TITLE.to_owned(),
        Some(channel) if is_dm(channel) => format!("Huddle with {channel}"),
        Some(channel) => format!("Huddle in #{channel}"),
    }
}
