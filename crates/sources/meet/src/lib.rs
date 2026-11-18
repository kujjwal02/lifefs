//! Parses the stored bodies of one Meet call into the common transcript. Each body is one line
//! the Meet extension sent for the call, or the app wrote for it: `{seq?, received_at, event}`.
//! The caller passes the call's bodies in stored order.

mod collect;
mod event;
mod summary;

use lifefs_core::{Platform, SpeakerNaming, Transcript, TranscriptOrigin};

pub use event::{
    CallEvent, CallPlatform, EndReason, HealthSource, MeetLine, ReadSource, RosterParticipant,
};
pub use summary::{CallStart, CallSummary, CaptionRefusal, caption_refusal, summarize};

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
            let mut deserializer = serde_json::Deserializer::from_slice(body.as_ref());
            serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
                ParseError::InvalidBody {
                    position: index + 1,
                    field: error.path().to_string(),
                    reason: error.inner().to_string(),
                }
            })
        })
        .collect()
}

/// Parses the bodies of one call into a transcript.
///
/// # Errors
///
/// Returns [`ParseError`] for a bad body or a call with no events.
pub fn parse<B: AsRef<[u8]>>(bodies: &[B]) -> Result<Transcript, ParseError> {
    let lines = read_lines(bodies)?;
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
    Ok(Transcript {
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
    })
}
