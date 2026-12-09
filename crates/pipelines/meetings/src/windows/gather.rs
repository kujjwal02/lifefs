//! The speech windows of a call: its `TranscriptWindow` lines gathered by capture and window
//! number, on the transcript's clock. Where a stem of a window has a `not_english` line, the
//! merge reads that line and drops the stem's `call_language` line (decision 120).

use std::collections::{BTreeMap, BTreeSet};

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, HeardAs, Stem, TimedWord, Transcript};
use lifefs_speakers::align::{CallSpeakers, RemoteSpeaker};
use lifefs_store::call_audio::CallAudioInput;

use super::{AudioMeasure, CallSpan, SpeechWindow, SpokenWord, WindowHearing};

/// The transcript windows in `lines`, by capture and window number, with word times moved from each
/// window's own start to the transcript's clock.
///
/// A window's span is the time its speech words can stand in for captions. It starts at the
/// earlier of its two stems' first samples. It ends at the later of the two stems' audio ends,
/// clipped to the next window's start, and never before its own start. The last window of a
/// capture segment is shorter than 5 minutes, so a fixed length would reach into a pause or the
/// next window. A window with a line that carries no audio length ends at its last speech word
/// instead, and captions after that word stay.
pub(super) fn speech_windows(
    captions: &Transcript,
    lines: &[CallAudioInput],
    speakers: Option<&CallSpeakers>,
) -> Vec<SpeechWindow> {
    // Each capture counts its windows from 0, so a rejoin's captures share window numbers. The
    // store places each window in its capture.
    let mut by_number: BTreeMap<(Option<Timestamp>, u32), SpeechWindow> = BTreeMap::new();
    let heard_not_english = not_english_stems(lines);
    for input in lines {
        match &input.line {
            CallAudioLine::TranscriptWindow {
                stem,
                window,
                window_started_at,
                words,
                audio,
                heard_as,
                ..
            } => {
                let stem_key = (input.capture_started_at, *window, *stem);
                let Some(hearing) = hearing_of(*heard_as, &stem_key, &heard_not_english) else {
                    continue;
                };
                let from_s = window_started_at
                    .duration_since(captions.started_at)
                    .as_secs_f64();
                let entry = by_number
                    .entry((input.capture_started_at, *window))
                    .or_insert_with(|| empty_window(from_s));
                if hearing == WindowHearing::NotEnglish {
                    entry.hearing = WindowHearing::NotEnglish;
                }
                // The two stems of a window start within a few samples of each other.
                entry.span.from_s = entry.span.from_s.min(from_s);
                let measure = std::mem::replace(&mut entry.measure, AudioMeasure::Words);
                entry.measure = measure.with(audio.as_ref(), from_s);
                match stem {
                    // The mic stem holds the owner alone and is not diarised.
                    Stem::Local => entry
                        .local
                        .extend(words.iter().map(|word| on_call_clock(word, from_s, None))),
                    Stem::Remote => entry.remote.extend(words.iter().map(|word| {
                        let speaker = speakers.and_then(|speakers| {
                            speaker_of(speakers, input, *window_started_at, word)
                        });
                        on_call_clock(word, from_s, speaker)
                    })),
                }
            }
            CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptsComplete { .. }
            | CallAudioLine::LanguageCheckComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. } => {}
        }
    }
    let mut windows: Vec<SpeechWindow> = by_number.into_values().collect();
    end_spans(&mut windows);
    windows
}

/// A window with no line read yet, starting `from_s` on the transcript's clock.
const fn empty_window(from_s: f64) -> SpeechWindow {
    SpeechWindow {
        span: CallSpan {
            from_s,
            to_s: from_s,
        },
        local: Vec::new(),
        remote: Vec::new(),
        measure: AudioMeasure::Audio {
            end_s: from_s,
            speech: Vec::new(),
        },
        hearing: WindowHearing::CallLanguage,
    }
}

/// How the merge reads a window line, or `None` when it drops the line: Deepgram's `multi`
/// words replace the Mac's words of the same stem.
fn hearing_of(
    heard_as: HeardAs,
    stem_key: &StemKey,
    heard_not_english: &BTreeSet<StemKey>,
) -> Option<WindowHearing> {
    match heard_as {
        HeardAs::NotEnglish => Some(WindowHearing::NotEnglish),
        HeardAs::CallLanguage if heard_not_english.contains(stem_key) => None,
        HeardAs::CallLanguage => Some(WindowHearing::CallLanguage),
    }
}

/// A stem of one window: the capture's start, the window number and the stem.
type StemKey = (Option<Timestamp>, u32, Stem);

/// The (capture, window, stem) keys that have a `not_english` line.
fn not_english_stems(lines: &[CallAudioInput]) -> BTreeSet<StemKey> {
    lines
        .iter()
        .filter_map(|input| match &input.line {
            CallAudioLine::TranscriptWindow {
                stem,
                window,
                heard_as: HeardAs::NotEnglish,
                ..
            } => Some((input.capture_started_at, *window, *stem)),
            CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::CaptureStarted { .. }
            | CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptsComplete { .. }
            | CallAudioLine::LanguageCheckComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. } => None,
        })
        .collect()
}

/// Sorts each window's words and ends its span at its audio's end, or at its last word when
/// the audio was not measured, clipped to the next window's start.
fn end_spans(windows: &mut [SpeechWindow]) {
    for window in windows.iter_mut() {
        window
            .local
            .sort_by(|first, second| first.start_s.total_cmp(&second.start_s));
        window
            .remote
            .sort_by(|first, second| first.start_s.total_cmp(&second.start_s));
    }
    let next_starts_s: Vec<f64> = windows
        .iter()
        .skip(1)
        .map(|window| window.span.from_s)
        .chain([f64::INFINITY])
        .collect();
    for (window, next_start_s) in windows.iter_mut().zip(next_starts_s) {
        let end_s = match &window.measure {
            AudioMeasure::Audio { end_s, .. } => *end_s,
            AudioMeasure::Words => window
                .local
                .iter()
                .chain(&window.remote)
                .map(|word| word.end_s)
                .fold(window.span.from_s, f64::max),
        };
        window.span.to_s = end_s.min(next_start_s).max(window.span.from_s);
    }
}

/// The speaker of a remote word, from the turns of its own capture. The turns count from the
/// capture's first sample, so the word's own moments are asked, never seconds on the
/// transcript's clock.
fn speaker_of(
    speakers: &CallSpeakers,
    input: &CallAudioInput,
    window_started_at: Timestamp,
    word: &TimedWord,
) -> Option<RemoteSpeaker> {
    let at = |ms: u32| {
        window_started_at
            .checked_add(SignedDuration::from_millis(i64::from(ms)))
            .unwrap_or(window_started_at)
    };
    speakers.speaker(input.capture_started_at, at(word.start_ms), at(word.end_ms))
}

fn on_call_clock(
    word: &TimedWord,
    window_from_s: f64,
    speaker: Option<RemoteSpeaker>,
) -> SpokenWord {
    SpokenWord {
        text: word.text.clone(),
        start_s: window_from_s + f64::from(word.start_ms) / 1000.0,
        end_s: window_from_s + f64::from(word.end_ms) / 1000.0,
        speaker,
    }
}
