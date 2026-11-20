//! Parses the stored bodies of one Meet call into the common transcript. Each body is one line
//! the Meet extension sent for the call, or the app wrote for it: `{seq?, received_at, event}`.
//! The caller passes the call's bodies in stored order.

mod collect;
mod event;
mod summary;

use lifefs_core::{Platform, SpeakerNaming, Transcript, TranscriptOrigin};
use strum::VariantNames as _;

pub use event::{
    CallEvent, CallPlatform, EndReason, HealthSource, MeetEnd, MeetLine, ReadSource,
    RosterParticipant,
};
pub use summary::{
    CallStart, CallSummary, CaptionRefusal, caption_refusal, clean_title, summarize,
};

/// A body that is not a Meet line, or a call with nothing to date it by.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// `field` is the path inside the body, such as `event.captions_on`.
    #[error("meet observation {position} field `{field}` is not valid: {reason}")]
    InvalidBody {
        /// 1-based place in the list the caller passed.
        position: usize,
        field: String,
        reason: String,
    },
    #[error("meet call has no events")]
    NoEvents,
    /// Every body failed to parse. The call needs a parser that reads them, so the step fails
    /// as `needs_code_fix` and a deploy runs it again.
    #[error("none of the {count} meet bodies is readable")]
    AllBodiesUnreadable { count: usize },
}

/// Reads each body as a Meet line, in order.
///
/// # Errors
///
/// Returns [`ParseError::InvalidBody`] naming the position and field of the first bad body.
pub fn read_lines<B: AsRef<[u8]>>(bodies: &[B]) -> Result<Vec<MeetLine>, ParseError> {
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

fn read_line(body: &[u8]) -> Result<MeetLine, (String, String)> {
    let mut line: serde_json::Value =
        serde_json::from_slice(body).map_err(|error| ("(body)".to_owned(), error.to_string()))?;
    let event = line
        .get_mut("event")
        .ok_or_else(|| ("event".to_owned(), "missing".to_owned()))?;
    *event = nest_under_kind(event.take())?;
    serde_path_to_error::deserialize(line)
        .map_err(|error| (error.path().to_string(), error.inner().to_string()))
}

fn nest_under_kind(event: serde_json::Value) -> Result<serde_json::Value, (String, String)> {
    let serde_json::Value::Object(mut fields) = event else {
        return Err(("event".to_owned(), "expected a JSON object".to_owned()));
    };
    let Some(serde_json::Value::String(kind)) = fields.remove("kind") else {
        return Err((
            "event.kind".to_owned(),
            "missing or not a string".to_owned(),
        ));
    };
    // The kinds come from `CallEvent` itself, so a new event kind is known the moment it is
    // added. A hand-kept list once missed `titled`, and every late title read as unknown.
    Ok(if CallEvent::VARIANTS.contains(&kind.as_str()) {
        serde_json::json!({ kind: fields })
    } else {
        serde_json::Value::String("unknown".to_owned())
    })
}

/// A call's transcript and how many stored bodies the parser could not read.
#[derive(Debug)]
pub struct ParsedCall {
    pub transcript: Transcript,
    /// Bodies skipped as unreadable. The host stores a body it could not parse as raw, so one
    /// bad body must not stop the readable captions from becoming a transcript.
    pub unreadable_bodies: usize,
    /// How long Meet reported captions unavailable, from the health lines.
    pub caption_refusal: CaptionRefusal,
}

/// Parses the bodies of one call into a transcript. An unreadable body is skipped and counted.
///
/// # Errors
///
/// Returns [`ParseError::AllBodiesUnreadable`] when no body is readable, and
/// [`ParseError::NoEvents`] when no readable body dates the call.
pub fn parse<B: AsRef<[u8]>>(bodies: &[B]) -> Result<ParsedCall, ParseError> {
    let lines: Vec<MeetLine> = bodies
        .iter()
        .filter_map(|body| read_line(body.as_ref()).ok())
        .collect();
    let unreadable_bodies = bodies.len() - lines.len();
    if lines.is_empty() && unreadable_bodies > 0 {
        return Err(ParseError::AllBodiesUnreadable {
            count: unreadable_bodies,
        });
    }
    let summary = summarize(&lines);
    let Some(started_at) = summary.started_at else {
        return Err(ParseError::NoEvents);
    };
    let ended_at = summary.last_at.unwrap_or(started_at).max(started_at);
    let (meeting_code, title) = summary
        .start
        .map_or((None, None), |start| (start.meeting_code, start.title));

    let collected = collect::collect(&lines);
    let my_speaker = collect::my_speaker(&collected.captions, &collected.attendees);
    let transcript = Transcript {
        source: TranscriptOrigin::MeetExtension,
        started_at,
        ended_at,
        platform: Platform::Meet,
        meeting_url: meeting_code.map(|code| format!("https://meet.google.com/{code}")),
        title,
        speaker_naming: SpeakerNaming::Real,
        my_speaker,
        attendees: collected.attendees,
        segments: collect::segments(collected.captions, started_at),
        chat_messages: collected.chat_messages,
        slack_huddle: None,
    };
    Ok(ParsedCall {
        caption_refusal: caption_refusal(&lines),
        transcript,
        unreadable_bodies,
    })
}
