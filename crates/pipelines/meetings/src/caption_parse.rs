//! Which parser reads a meeting input's observations into its captions. The transcribe step, the
//! deploy probe and the Mac's caption question (decision 151) read through here, so one module
//! owns which parser reads a source.

use lifefs_core::{SourceKind, Transcript};
use lifefs_store::InputObservation;

use crate::fault::StepFault;

/// The captions of one call and the bodies the parser skipped.
pub(crate) struct Parsed {
    pub(crate) captions: Transcript,
    pub(crate) unreadable_bodies: usize,
}

/// Whether a call's input lines hold a caption line this build can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionPresence {
    /// At least one caption line.
    Captioned,
    /// No input line, no caption line among them, or none the parser can read: a call whose
    /// captions do not read is heard from its audio.
    Uncaptioned,
}

/// Whether `observations`, a call's input lines, hold a caption line, by the parser the
/// transcribe step reads them with.
#[must_use]
pub fn caption_presence(observations: &[InputObservation]) -> CaptionPresence {
    let InputSourceKind::One(source_kind) = input_source_kind(observations) else {
        return CaptionPresence::Uncaptioned;
    };
    let bodies: Vec<&[u8]> = observations
        .iter()
        .map(|observation| observation.raw.as_slice())
        .collect();
    match parse(source_kind, &bodies) {
        Ok(parsed) if !parsed.captions.segments.is_empty() => CaptionPresence::Captioned,
        Ok(_) | Err(_) => CaptionPresence::Uncaptioned,
    }
}

/// How many of an input revision's bodies this build's parser skips as unreadable. The parser
/// is chosen as the transcribe step chooses it, mixed-kinds check included. A parse that fails
/// as a whole reads none better than before, so it counts as the worst case. The deploy probe
/// calls this.
#[must_use]
pub fn unreadable_count(observations: &[InputObservation]) -> u32 {
    let source_kind = match input_source_kind(observations) {
        InputSourceKind::One(source_kind) => source_kind,
        InputSourceKind::Empty | InputSourceKind::Mixed => return u32::MAX,
    };
    let bodies: Vec<&[u8]> = observations
        .iter()
        .map(|observation| observation.raw.as_slice())
        .collect();
    match parse(source_kind, &bodies) {
        Ok(parsed) => u32::try_from(parsed.unreadable_bodies).unwrap_or(u32::MAX),
        Err(_) => u32::MAX,
    }
}

// A parse error names the body position and field, never content; it still stays out of logs
// because the reason can quote a value.
pub(crate) fn parse(source_kind: SourceKind, bodies: &[&[u8]]) -> Result<Parsed, StepFault> {
    match source_kind {
        SourceKind::Meet => lifefs_source_meet::parse(bodies)
            .map(|parsed| Parsed {
                captions: parsed.transcript,
                unreadable_bodies: parsed.unreadable_bodies,
            })
            .map_err(|error| StepFault::needs_code_fix(error.to_string())),
        SourceKind::SlackHuddle => lifefs_source_slack_huddle::parse(bodies)
            .map(|captions| Parsed {
                captions,
                unreadable_bodies: 0,
            })
            .map_err(|error| StepFault::needs_code_fix(error.to_string())),
        // A meeting belongs to the source that opened its call, never to call audio.
        SourceKind::GoogleCalendar | SourceKind::McLegacy | SourceKind::CallAudio => {
            Err(StepFault::needs_code_fix(format!(
                "source kind {source_kind} has no transcript parser"
            )))
        }
    }
}

/// The source kinds of an input revision's observations. One parser reads one kind.
pub(crate) enum InputSourceKind {
    Empty,
    One(SourceKind),
    Mixed,
}

pub(crate) fn input_source_kind(observations: &[InputObservation]) -> InputSourceKind {
    let Some(first) = observations.first() else {
        return InputSourceKind::Empty;
    };
    let source_kind = first.source_kind;
    if observations
        .iter()
        .any(|observation| observation.source_kind != source_kind)
    {
        InputSourceKind::Mixed
    } else {
        InputSourceKind::One(source_kind)
    }
}
