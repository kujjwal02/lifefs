//! The caption checks that cost nothing: empty, too few lines, failed, and in another language,
//! for the whole call or one window of it. From mc `transcribe/checks.rs`; the Meet refusal
//! rule reads the parser's sum of Meet's health lines, carried on the transcript, instead of the
//! raw call log.

use lifefs_core::{HuddleHealth, Transcript};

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
const MIN_REFUSAL_MS: u64 = 2 * 60 * 1000;
/// ...and fewer caption events than this arrived per minute of it. Working captions send
/// hundreds per minute, and Meet often reports captions unavailable while its data channels
/// keep sending them.
const MAX_CAPTION_EVENTS_PER_REFUSED_MIN: f64 = 2.0;

/// Over this share of caption letters outside the Latin script means another language.
const MAX_NON_LATIN_SHARE: f64 = 0.2;

/// Whether a caption line is speech, not a Slack huddle event.
pub(crate) fn is_speech(text: &str) -> bool {
    !HUDDLE_EVENT_TEXTS.contains(&text.trim())
}

/// The first call-level check the captions fail, or `None` when they pass all of them.
pub(super) fn first_failed(captions: &Transcript) -> Option<SpeechReason> {
    if captions.segments.is_empty() {
        return Some(SpeechReason::Empty);
    }
    if captions.segments.len() < MIN_CAPTION_SEGMENTS {
        return Some(SpeechReason::TooFew);
    }
    if have_failed(captions) {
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

/// Whether the call app reported its captions off or unreadable: a huddle's caption health, or
/// for Meet a long refusal with almost no caption events in it.
fn have_failed(captions: &Transcript) -> bool {
    let huddle_failed = captions
        .slack_huddle
        .as_ref()
        .is_some_and(|huddle| match huddle.health {
            HuddleHealth::CaptionsOff | HuddleHealth::Broken => true,
            HuddleHealth::Healthy | HuddleHealth::Untested | HuddleHealth::Degraded => false,
        });
    let meet_refused = captions.caption_refusal.is_some_and(|refusal| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a refusal is far shorter than 2^52 ms"
        )]
        let refused_min = refusal.refused_ms as f64 / 60_000.0;
        let events_per_min = f64::from(refusal.caption_event_count) / refused_min.max(1.0);
        refusal.refused_ms > MIN_REFUSAL_MS && events_per_min < MAX_CAPTION_EVENTS_PER_REFUSED_MIN
    });
    huddle_failed || meet_refused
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
