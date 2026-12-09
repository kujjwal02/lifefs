//! The made-up audio lines of the first call, in the order the desktop writes them.

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, CallKey, HeardAs, Stem, SttProvider, TimedWord};

use super::CALL_LENGTH_S;

/// Capture starts 2 s into the call and stops 2 s before its end, as scheduling gives it.
const CAPTURE_EDGE_S: i64 = 2;
const WINDOW_LENGTH_S: i64 = 300;
/// Each stem speaks 40 words of 400 ms, 100 ms apart: 20 s of speech per stem and window.
const WORDS_PER_STEM: u32 = 40;
const WORD_LENGTH_MS: u32 = 400;
const WORD_STRIDE_MS: u32 = 500;
const LOCAL_SPEECH_FROM_MS: u32 = 5_000;
const REMOTE_SPEECH_FROM_MS: u32 = 30_000;
/// Words no caption holds. `facts` counts the transcript segments that hold one, and the two
/// stems share none, so the echo check drops nothing.
const LOCAL_WORDS: [&str; 3] = ["harbour", "lantern", "orchard"];
const REMOTE_WORDS: [&str; 3] = ["granite", "meadow", "juniper"];
/// `capture_started`, two windows of two stems, `capture_ended`, `transcripts_complete`.
pub(super) const AUDIO_LINE_COUNT: usize = 7;
pub(super) const WINDOW_LINE_COUNT: usize = 4;

/// The audio lines of the first call, in the order the desktop writes them. Window 0 overlaps
/// the captioned part; window 1 lies in the part with no captions.
pub(super) fn audio_lines(key: &CallKey, call_started_at: Timestamp) -> Vec<CallAudioLine> {
    let at = |call_s: i64| call_started_at + SignedDuration::from_secs(call_s);
    let capture_ended_at = at(CALL_LENGTH_S - CAPTURE_EDGE_S);
    let mut lines = vec![CallAudioLine::CaptureStarted {
        call_key: key.clone(),
        at: at(CAPTURE_EDGE_S),
    }];
    for (window, window_from_s) in [(0, CAPTURE_EDGE_S), (1, CAPTURE_EDGE_S + WINDOW_LENGTH_S)] {
        for (stem, texts, from_ms) in [
            (Stem::Local, LOCAL_WORDS, LOCAL_SPEECH_FROM_MS),
            (Stem::Remote, REMOTE_WORDS, REMOTE_SPEECH_FROM_MS),
        ] {
            lines.push(CallAudioLine::TranscriptWindow {
                call_key: key.clone(),
                stem,
                window,
                window_started_at: at(window_from_s),
                provider: SttProvider::Parakeet,
                words: words(texts, from_ms),
                audio: None,
                heard_as: HeardAs::CallLanguage,
            });
        }
    }
    lines.push(CallAudioLine::CaptureEnded {
        call_key: key.clone(),
        at: capture_ended_at,
    });
    lines.push(CallAudioLine::TranscriptsComplete {
        call_key: key.clone(),
        at: capture_ended_at,
    });
    lines
}

fn words(texts: [&str; 3], from_ms: u32) -> Vec<TimedWord> {
    (0..WORDS_PER_STEM)
        .zip(texts.iter().cycle())
        .map(|(number, text)| {
            let start_ms = from_ms + number * WORD_STRIDE_MS;
            TimedWord {
                text: (*text).to_owned(),
                start_ms,
                end_ms: start_ms + WORD_LENGTH_MS,
            }
        })
        .collect()
}

pub(super) const fn kind(line: &CallAudioLine) -> &'static str {
    match line {
        CallAudioLine::CaptureStarted { .. } => "capture_started",
        CallAudioLine::CaptureEnded { .. } => "capture_ended",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Local,
            window: 0,
            ..
        } => "transcript_window 0 local",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Remote,
            window: 0,
            ..
        } => "transcript_window 0 remote",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Local, ..
        } => "transcript_window 1 local",
        CallAudioLine::TranscriptWindow {
            stem: Stem::Remote, ..
        } => "transcript_window 1 remote",
        CallAudioLine::TranscriptsComplete { .. } => "transcripts_complete",
        CallAudioLine::LanguageCheckComplete { .. } => "language_check_complete",
        CallAudioLine::MediaFinalized { .. } => "media_finalized",
        CallAudioLine::Diarization { .. } => "diarization",
        CallAudioLine::MediaArchived { .. } => "media_archived",
        CallAudioLine::MediaFinalizeFailed { .. } => "media_finalize_failed",
        CallAudioLine::MediaPurged { .. } => "media_purged",
        CallAudioLine::MediaPurgeKept { .. } => "media_purge_kept",
        CallAudioLine::MediaRestored { .. } => "media_restored",
        CallAudioLine::MediaErased { .. } => "media_erased",
        CallAudioLine::MediaFragments { .. } => "media_fragments",
    }
}
