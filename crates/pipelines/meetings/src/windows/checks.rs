//! The caption checks that cost nothing: empty, too few lines, failed, and in another language,
//! for the whole call or one window of it. From mc `transcribe/checks.rs`; the Meet refusal
//! rule reads the parser's sum of Meet's health lines instead of the raw call log.

use jiff::SignedDuration;
use lifefs_core::{HuddleHealth, Transcript};
use lifefs_source_meet::CaptionRefusal;

use super::SpeechReason;
use crate::short_call::MIN_CAPTION_SEGMENTS;

/// Slack writes these into a huddle's captions as the person's line. They are no speech.
const HUDDLE_EVENT_TEXTS: [&str; 4] = [
    "joined the huddle.",
    "left the huddle.",
    "started screen sharing.",
    "stopped screen sharing.",
];

/// Meet reported captions unavailable for longer than this...
const MIN_REFUSAL: SignedDuration = SignedDuration::from_mins(2);
/// ...and fewer caption events than this arrived per minute of it. Working captions send
/// hundreds per minute, and Meet often reports captions unavailable while its data channels
/// keep sending them.
const MAX_CAPTION_EVENTS_PER_REFUSED_MIN: f64 = 2.0;

/// What the call source reported about its captions besides the lines.
pub(crate) enum CaptionReport {
    /// A huddle carries its caption health in the transcript.
    InTranscript,
    /// Meet's health lines: how long it refused captions.
    Meet(CaptionRefusal),
}

/// Over this share of caption letters outside the Latin script means another language.
const MAX_NON_LATIN_SHARE: f64 = 0.2;

/// Whether a caption line is speech, not a Slack huddle event.
pub(super) fn is_speech(text: &str) -> bool {
    !HUDDLE_EVENT_TEXTS.contains(&text.trim())
}

/// The first call-level check the captions fail, or `None` when they pass all of them.
pub(super) fn first_failed(captions: &Transcript, report: &CaptionReport) -> Option<SpeechReason> {
    if captions.segments.is_empty() {
        return Some(SpeechReason::Empty);
    }
    if captions.segments.len() < MIN_CAPTION_SEGMENTS {
        return Some(SpeechReason::TooFew);
    }
    if have_failed(captions, report) {
        return Some(SpeechReason::Failed);
    }
    let lines: Vec<&str> = captions
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .filter(|text| is_speech(text))
        .collect();
    is_other_language(&lines).then_some(SpeechReason::OtherLanguage)
}

/// Whether the call app reported its captions off or unreadable. For Meet, a long refusal with
/// almost no caption events in it.
fn have_failed(captions: &Transcript, report: &CaptionReport) -> bool {
    match report {
        CaptionReport::InTranscript => {
            captions
                .slack_huddle
                .as_ref()
                .is_some_and(|huddle| match huddle.health {
                    HuddleHealth::CaptionsOff | HuddleHealth::Broken => true,
                    HuddleHealth::Healthy | HuddleHealth::Untested | HuddleHealth::Degraded => {
                        false
                    }
                })
        }
        CaptionReport::Meet(refusal) => {
            let refused_min = refusal.refused_for.as_secs_f64() / 60.0;
            #[expect(
                clippy::cast_precision_loss,
                reason = "a call has far fewer than 2^52 caption events"
            )]
            let events_per_min = refusal.caption_event_count as f64 / refused_min.max(1.0);
            refusal.refused_for > MIN_REFUSAL
                && events_per_min < MAX_CAPTION_EVENTS_PER_REFUSED_MIN
        }
    }
}

/// Whether `lines` are mostly outside the Latin script, or read reliably as a language other
/// than English.
pub(super) fn is_other_language(lines: &[&str]) -> bool {
    let text = lines.join("\n");
    let (letter_count, non_latin_count) = text
        .chars()
        .filter(|character| character.is_alphabetic())
        .fold((0_u32, 0_u32), |(letters, non_latin), character| {
            (
                letters.saturating_add(1),
                non_latin.saturating_add(u32::from(!is_latin(character))),
            )
        });
    let non_latin_share = if letter_count == 0 {
        0.0
    } else {
        f64::from(non_latin_count) / f64::from(letter_count)
    };
    let is_reliably_other = whatlang::detect(&text)
        .is_some_and(|detected| detected.is_reliable() && detected.lang() != whatlang::Lang::Eng);
    non_latin_share > MAX_NON_LATIN_SHARE || is_reliably_other
}

// Basic Latin, Latin-1, Latin Extended-A and -B, and Latin Extended Additional.
fn is_latin(character: char) -> bool {
    character.is_ascii_alphabetic()
        || ('\u{00C0}'..='\u{024F}').contains(&character)
        || ('\u{1E00}'..='\u{1EFF}').contains(&character)
}
