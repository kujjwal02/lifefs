//! The merge of captions with speech-to-text, per 5-minute window of the capture. A window
//! keeps its caption lines unless mc's caption checks fail for it (empty, too few, failed,
//! sparse, other script, or a stored model verdict that the captions are garbled or in another
//! language); then the desktop's speech words for that window replace them. The merge is pure:
//! the transcribe step reads the inputs and stores the output.
//!
//! mc's spoken-language check is not here: its clips need the stems, which stay on the desktop.

mod checks;
mod plan;
mod timeline;

pub(crate) use checks::is_speech;

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{CallAudioLine, Stem, TimedWord, Transcript, WindowAudio};
use lifefs_speakers::align::{CallSpeakers, RemoteSpeaker};
use lifefs_store::call_audio::CallAudioInput;

use crate::coherence::{CaptionReading, CaptionVerdict};

/// Why a window takes its lines from speech-to-text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpeechReason {
    /// The call has no caption line.
    Empty,
    /// The call has too few caption lines for a note.
    TooFew,
    /// The call app reported its captions off or unreadable.
    Failed,
    /// The window's captions hold too few words for the speech in it.
    Sparse,
    /// The captions are in another script or language, by the script count or the model.
    OtherLanguage,
    /// The model read the captions as English words that make no sense together.
    Garbled,
}

impl SpeechReason {
    /// The call-level reason the model's reading gives, or `None` when it gives none.
    const fn of_reading(reading: CaptionReading) -> Option<Self> {
        match reading {
            CaptionReading::NotJudged | CaptionReading::Judged(CaptionVerdict::Coherent) => None,
            CaptionReading::Judged(CaptionVerdict::Garbled) => Some(Self::Garbled),
            CaptionReading::Judged(CaptionVerdict::OtherLanguage) => Some(Self::OtherLanguage),
        }
    }
}

/// A stretch of the call, in seconds from the transcript's start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallSpan {
    pub from_s: f64,
    pub to_s: f64,
}

impl CallSpan {
    fn contains(self, call_s: f64) -> bool {
        self.from_s <= call_s && call_s < self.to_s
    }
}

/// One speech word on the transcript's clock. A remote word carries the speaker whose turn in
/// its own capture it falls in; a mic word, and a remote word of a capture with no diarization
/// or in no turn, has none.
#[derive(Debug, Clone)]
struct SpokenWord {
    text: String,
    start_s: f64,
    end_s: f64,
    speaker: Option<RemoteSpeaker>,
}

/// The speech words of one window of the capture, per stem.
struct SpeechWindow {
    span: CallSpan,
    local: Vec<SpokenWord>,
    remote: Vec<SpokenWord>,
    measure: AudioMeasure,
}

/// What the window's lines say about its audio, on the transcript's clock.
enum AudioMeasure {
    /// Every stem line of the window carries its audio length and its voice detector speech.
    Audio {
        /// The later end of the stems' audio.
        end_s: f64,
        /// The speech of both stems, overlaps included.
        speech: Vec<CallSpan>,
    },
    /// A line of the window came from a desktop that did not measure its audio. The words
    /// stand in for both.
    Words,
}

impl AudioMeasure {
    /// The measure with one more stem line's audio, starting `window_from_s` on the
    /// transcript's clock.
    fn with(self, audio: Option<&WindowAudio>, window_from_s: f64) -> Self {
        let on_clock = |ms: u32| window_from_s + f64::from(ms) / 1000.0;
        match (self, audio) {
            (Self::Audio { end_s, mut speech }, Some(audio)) => {
                speech.extend(audio.speech.iter().map(|span| CallSpan {
                    from_s: on_clock(span.start_ms),
                    to_s: on_clock(span.end_ms),
                }));
                Self::Audio {
                    end_s: end_s.max(on_clock(audio.length_ms)),
                    speech,
                }
            }
            (Self::Audio { .. } | Self::Words, None) | (Self::Words, Some(_)) => Self::Words,
        }
    }
}

/// How many of each the merge made or dropped. Counts only, so they may reach logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MergeCounts {
    pub caption_lines: usize,
    pub speech_lines: usize,
    pub echo_words: usize,
    /// Remote speech lines no caption speaker overlaps.
    pub unnamed_lines: usize,
}

/// Where a line of the merged transcript came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineOrigin {
    /// The call app's captions.
    Caption,
    /// Speech-to-text of the user's mic stem.
    MicSpeech,
    /// Speech-to-text of the remote stem.
    RemoteSpeech(RemoteNaming),
}

/// Whether the captions named a remote speech line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteNaming {
    /// A caption speaker overlaps the line, or the call has one other attendee.
    Captioned,
    /// Nothing in the captions names the line. Its text label is a placeholder the speaker
    /// labels step replaces from the line's speaker number.
    Unnamed,
}

/// The merged transcript, with the origin of each of its segments in the same order.
#[derive(Debug, Clone)]
pub(crate) struct Merged {
    pub transcript: Transcript,
    pub counts: MergeCounts,
    pub origins: Vec<LineOrigin>,
}

/// The caption transcript with the windows that fail the caption checks replaced by the speech
/// in `lines`. With no speech lines, or when every window keeps its captions, the reply is the
/// captions from the capture's start (see [`from_capture_start`]). `speakers` splits the remote
/// speech into one line per speaker, each capture by its own turns. A free check's call flag
/// wins over `reading`, the model's stored verdict on the captions.
pub(crate) fn merged_transcript(
    captions: &Transcript,
    lines: &[CallAudioInput],
    speakers: Option<&CallSpeakers>,
    reading: CaptionReading,
) -> Merged {
    let windows = speech_windows(captions, lines, speakers);
    let call_flag = checks::first_failed(captions).or_else(|| SpeechReason::of_reading(reading));
    let plans = plan::plan(captions, &windows, call_flag);
    let mut speech_spans = Vec::new();
    let mut speech_lines = Vec::new();
    for (window, plan) in windows.iter().zip(&plans) {
        match plan.speech {
            Some(
                SpeechReason::Empty
                | SpeechReason::TooFew
                | SpeechReason::Failed
                | SpeechReason::Sparse
                | SpeechReason::OtherLanguage
                | SpeechReason::Garbled,
            ) => {
                speech_spans.push(plan.span);
                speech_lines.extend(timeline::speech_lines(Stem::Local, &window.local));
                speech_lines.extend(timeline::speech_lines(Stem::Remote, &window.remote));
            }
            None => {}
        }
    }
    if speech_spans.is_empty() {
        let counts = MergeCounts {
            caption_lines: captions.segments.len(),
            speech_lines: 0,
            echo_words: 0,
            unnamed_lines: 0,
        };
        return Merged {
            transcript: from_capture_start(captions, lines),
            counts,
            origins: vec![LineOrigin::Caption; captions.segments.len()],
        };
    }
    timeline::merged(captions, &speech_spans, speech_lines)
}

/// Whether a model verdict on the captions can change the merge: no free check flags the call,
/// and a window with speech keeps captions a `Garbled` flag would replace. The model call costs
/// a turn, so only captions that pass every free check pay it, as in mc.
#[expect(
    dead_code,
    reason = "the caption check job calls it once JobKind::CaptionCheck exists"
)]
pub(crate) fn is_caption_check_due(captions: &Transcript, lines: &[CallAudioInput]) -> bool {
    checks::first_failed(captions).is_none()
        && plan::flag_changes_plan(captions, &speech_windows(captions, lines, None))
}

/// The captions, starting when the capture started when that is before the first caption
/// event, with every line's seconds moved forward by the gap. The speech path starts at its
/// first word instead (see `timeline::merged`), which can be later than the capture start.
fn from_capture_start(captions: &Transcript, lines: &[CallAudioInput]) -> Transcript {
    let capture_started_at = lines
        .iter()
        .filter_map(|input| match &input.line {
            CallAudioLine::CaptureStarted { at, .. } => Some(*at),
            CallAudioLine::CaptureEnded { .. }
            | CallAudioLine::TranscriptWindow { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::TranscriptsComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. } => None,
        })
        .min();
    let mut transcript = captions.clone();
    let Some(started_at) = capture_started_at.filter(|at| *at < captions.started_at) else {
        return transcript;
    };
    let gap_s = captions.started_at.duration_since(started_at).as_secs_f64();
    for segment in &mut transcript.segments {
        segment.start_s += gap_s;
        segment.end_s += gap_s;
    }
    transcript.started_at = started_at;
    transcript
}

/// The transcript windows in `lines`, by capture and window number, with word times moved from each
/// window's own start to the transcript's clock.
///
/// A window's span is the time its speech words can stand in for captions. It starts at the
/// earlier of its two stems' first samples. It ends at the later of the two stems' audio ends,
/// clipped to the next window's start, and never before its own start. The last window of a
/// capture segment is shorter than 5 minutes, so a fixed length would reach into a pause or the
/// next window. A window with a line that carries no audio length ends at its last speech word
/// instead, and captions after that word stay.
fn speech_windows(
    captions: &Transcript,
    lines: &[CallAudioInput],
    speakers: Option<&CallSpeakers>,
) -> Vec<SpeechWindow> {
    // Each capture counts its windows from 0, so a rejoin's captures share window numbers. The
    // store places each window in its capture.
    let mut by_number: BTreeMap<(Option<Timestamp>, u32), SpeechWindow> = BTreeMap::new();
    for input in lines {
        match &input.line {
            CallAudioLine::TranscriptWindow {
                stem,
                window,
                window_started_at,
                words,
                audio,
                ..
            } => {
                let from_s = window_started_at
                    .duration_since(captions.started_at)
                    .as_secs_f64();
                let entry = by_number
                    .entry((input.capture_started_at, *window))
                    .or_insert_with(|| SpeechWindow {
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
                    });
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
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::Diarization { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. } => {}
        }
    }
    let mut windows: Vec<SpeechWindow> = by_number.into_values().collect();
    end_spans(&mut windows);
    windows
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
