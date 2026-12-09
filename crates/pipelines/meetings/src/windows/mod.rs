//! The merge of captions with speech-to-text, per 5-minute window of the capture. A window
//! keeps its caption lines unless mc's caption checks fail for it (empty, too few, failed,
//! sparse, other script, or a stored model verdict that the captions are garbled or in another
//! language), the owner forced speech for the call, or the Mac heard the window as not English;
//! then the desktop's speech words for that window replace them. The merge is pure: the
//! transcribe step reads the inputs and stores the output.
//!
//! mc's spoken-language check is not here: its clips need the stems, which stay on the desktop.
//! The Mac sends its verdict as `heard_as` on each window line (decision 120).

mod call_flag;
mod checks;
mod gather;
mod plan;
mod timeline;

pub(crate) use call_flag::{CallJudgement, TranscriptMode};
pub(crate) use checks::is_speech;

use lifefs_core::{CallAudioLine, Stem, Transcript, WindowAudio};
use lifefs_speakers::align::{CallSpeakers, RemoteSpeaker};
use lifefs_store::call_audio::CallAudioInput;

use gather::speech_windows;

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
    /// The owner marked the call for speech-to-text (decision 121).
    Forced,
    /// The Mac heard the window as not English and Deepgram heard it in `multi` (decision 120).
    /// Meet writes dense garbled English over Hinglish, so caption density does not keep it.
    NonEnglishSpeech,
}

impl SpeechReason {
    /// The `transcript.speech_reason` log value.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::TooFew => "too_few",
            Self::Failed => "failed",
            Self::Sparse => "sparse",
            Self::OtherLanguage => "other_language",
            Self::Garbled => "garbled",
            Self::Forced => "forced",
            Self::NonEnglishSpeech => "non_english_speech",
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
    hearing: WindowHearing,
}

/// Which lines of a window the merge reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowHearing {
    /// The lines heard in the call's language.
    CallLanguage,
    /// A stem of the window has a `not_english` line; the merge reads those and drops the
    /// window's `call_language` lines of the same stem.
    NotEnglish,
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
    pub speech: SpeechTally,
}

/// The windows that took speech-to-text, and why the earliest of them did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpeechTally {
    pub windows: usize,
    pub first_reason: Option<SpeechReason>,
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
/// speech into one line per speaker, each capture by its own turns. `judgement` holds the owner's
/// mark and the model's stored verdict on the captions (see [`CallJudgement::flag`]).
pub(crate) fn merged_transcript(
    captions: &Transcript,
    lines: &[CallAudioInput],
    speakers: Option<&CallSpeakers>,
    judgement: CallJudgement,
) -> Merged {
    let windows = speech_windows(captions, lines, speakers);
    let call_flag = judgement.flag(captions);
    let plans = plan::plan(captions, &windows, call_flag);
    let mut speech_spans = Vec::new();
    let mut speech_lines = Vec::new();
    let mut tally = SpeechTally {
        windows: 0,
        first_reason: None,
    };
    for (window, plan) in windows.iter().zip(&plans) {
        match plan.speech {
            Some(
                reason @ (SpeechReason::Empty
                | SpeechReason::TooFew
                | SpeechReason::Failed
                | SpeechReason::Sparse
                | SpeechReason::OtherLanguage
                | SpeechReason::Garbled
                | SpeechReason::Forced
                | SpeechReason::NonEnglishSpeech),
            ) => {
                speech_spans.push(plan.span);
                speech_lines.extend(timeline::speech_lines(Stem::Local, &window.local));
                speech_lines.extend(timeline::speech_lines(Stem::Remote, &window.remote));
                tally.windows += 1;
                tally.first_reason = tally.first_reason.or(Some(reason));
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
            speech: tally,
        };
        return Merged {
            transcript: from_capture_start(captions, lines),
            counts,
            origins: vec![LineOrigin::Caption; captions.segments.len()],
        };
    }
    timeline::merged(captions, &speech_spans, speech_lines, tally)
}

/// Whether a model verdict on the captions can change the merge: the call is not forced, no
/// free check flags it, and a window with speech keeps captions a `Garbled` flag would replace.
/// The model call costs a turn, so only captions that pass every free check pay it, as in mc.
pub(crate) fn is_caption_check_due(
    captions: &Transcript,
    lines: &[CallAudioInput],
    mode: TranscriptMode,
) -> bool {
    mode == TranscriptMode::Merge
        && checks::first_failed(captions).is_none()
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
            | CallAudioLine::LanguageCheckComplete { .. }
            | CallAudioLine::MediaFinalized { .. }
            | CallAudioLine::MediaArchived { .. }
            | CallAudioLine::MediaPurged { .. }
            | CallAudioLine::MediaFinalizeFailed { .. }
            | CallAudioLine::MediaPurgeKept { .. }
            | CallAudioLine::MediaRestored { .. }
            | CallAudioLine::MediaErased { .. }
            | CallAudioLine::MediaFragments { .. } => None,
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
