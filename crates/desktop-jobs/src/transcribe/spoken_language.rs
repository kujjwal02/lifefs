//! The spoken-language check of a call whose language is English (decision 120). Clips of the
//! call's speech (`clip_plan`, at most 120 s) go to Deepgram in `multi`, which tags each word
//! with its language. A window whose clips are mostly not English is heard by Deepgram in
//! `multi`; every other window stays on the Mac's model, so its audio never leaves the Mac. From
//! mc `transcribe/requests.rs` (`language_check`, 20 % share), per window instead of per call.
//!
//! The verdicts are pinned in the call folder with the speech spans the detector found, so a
//! resumed run spends no second check and the `multi` hearing runs no second detector pass. The
//! clip audio of every request is written down before it goes out (`SPEND_FILE_NAME`): once a
//! call's requests spent `BUDGET_MS`, the check is refused and every window settles as English.
//! A failed request is no failure of the transcribe step: every window is then heard on the Mac,
//! and a later step checks again.
//!
//! A call with more than 15 speech windows gets 15 sampled. An unsampled window is not English
//! only when its sampled neighbours on both sides are ([`neighbour_verdict`]).

mod clip_plan;
mod request;

use std::collections::BTreeMap;
use std::path::Path;

use lifefs_settings::CallLanguage;
use lifefs_stt::{DeepgramProxy, SpeechSpan, SttError, read_tagged_words};
use lifefs_stt_local::SpeechDetector;
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::language::{CallSpeech, SpeechRoute};
use crate::stems::StemWindow;
use crate::step_record::{save_record, saved_record};
use clip_plan::StemSpeech;
use request::{Requested, joined, requested_reply, whole_ms, window_at};

/// The pinned verdicts of one call.
const SPOKEN_LANGUAGE_FILE_NAME: &str = "spoken-language.json";
/// Fewer tagged words than this in a window's clips give no language signal.
const MIN_TAGGED_WORDS: u32 = 8;
/// A window with this share of words not tagged English or more is heard in `multi`.
const MIN_NON_ENGLISH_SHARE: f64 = 0.2;
const ENGLISH_TAG: &str = "en";
/// `read_stem_samples` gives 16 kHz mono.
const SAMPLES_PER_MS: u64 = 16;

/// What the check heard in one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WindowLanguage {
    English,
    NotEnglish,
    /// Too few words came back, or the window had too little speech to check. Heard as
    /// English: audio leaves the Mac only on evidence.
    Unheard,
}

/// Where a window's verdict came from. Counts only, so they may reach logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub(crate) enum Evidence {
    /// The window's own clips.
    Clips {
        tagged_words: u32,
        non_english_words: u32,
    },
    /// No clip of its own in a call with more speech windows than the budget clips; the
    /// nearest clipped window on each side decided (see [`neighbour_verdict`]).
    Neighbours,
    /// Too little speech to check.
    NoSpeech,
    /// The call's requests spent the budget before this check ran; nothing is judged.
    BudgetSpent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WindowVerdict {
    pub window: u32,
    pub language: WindowLanguage,
    pub evidence: Evidence,
}

/// The pinned verdicts of every window of the call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SpokenLanguages {
    pub windows: Vec<WindowVerdict>,
    /// The audio the check sent, gaps between pieces included.
    #[serde(default)]
    pub clip_ms: u64,
    /// What the detector marked as speech in each stem window, so the `multi` hearing of a
    /// window does not run the detector again. Empty in a record written before it was pinned.
    #[serde(default)]
    speech: Vec<StemSpeech>,
}

impl SpokenLanguages {
    /// The speech the detector found in `window`, or `None` for a record that did not pin it.
    pub(crate) fn speech_of(&self, window: &StemWindow) -> Option<Vec<SpeechSpan>> {
        self.speech
            .iter()
            .find(|stem| stem.window == window.window && stem.stem == window.stem)
            .map(|stem| stem.spans.clone())
    }

    /// The verdict of `window`; a window the check did not list had no speech.
    pub(crate) fn of(&self, window: u32) -> WindowLanguage {
        self.windows
            .iter()
            .find(|verdict| verdict.window == window)
            .map_or(WindowLanguage::Unheard, |verdict| verdict.language)
    }

    pub(crate) fn not_english_count(&self) -> usize {
        self.windows
            .iter()
            .filter(|verdict| verdict.language == WindowLanguage::NotEnglish)
            .count()
    }
}

/// What the check gave this run.
pub(crate) enum Detection {
    /// The call is not one the check runs for: its language is not English or its route is
    /// not on the Mac.
    NotApplicable,
    Heard(SpokenLanguages),
    /// The call's earlier requests spent the budget, so this one was not sent. Every window is
    /// pinned as English.
    BudgetSpent {
        spent_clip_ms: u64,
    },
    /// Deepgram gave no reply. Every window is heard on the Mac this run.
    Failed(SttError),
}

/// Which engine hears one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowEngine {
    /// The call's pinned route, as before the check existed.
    CallRoute,
    /// Deepgram in `multi`, both stems.
    DeepgramMulti,
}

/// Whether the check runs for a call heard as `speech`.
pub(crate) const fn is_checked(speech: CallSpeech) -> bool {
    matches!(
        (speech.language, speech.route),
        (CallLanguage::English, SpeechRoute::OnMac)
    )
}

/// The engine for a window with `language`.
pub(crate) const fn engine_for(language: WindowLanguage) -> WindowEngine {
    match language {
        WindowLanguage::NotEnglish => WindowEngine::DeepgramMulti,
        WindowLanguage::English | WindowLanguage::Unheard => WindowEngine::CallRoute,
    }
}

/// The pinned verdicts in `folder`, or the check's verdicts for `windows`, then pinned.
///
/// # Errors
///
/// A local failure: a stem that does not read, the detector, the reply cache, or the record.
/// A Deepgram failure is `Detection::Failed`, never an error.
pub(crate) fn detected(
    folder: &Path,
    speech: CallSpeech,
    windows: &[StemWindow],
    detector: &SpeechDetector,
    deepgram: &DeepgramProxy,
) -> Result<Detection, DesktopJobError> {
    if !is_checked(speech) {
        return Ok(Detection::NotApplicable);
    }
    if let Some(pinned) = saved_record::<SpokenLanguages>(folder, SPOKEN_LANGUAGE_FILE_NAME)? {
        return Ok(Detection::Heard(pinned));
    }
    let stem_speech = speech_of_windows(windows, detector)?;
    let plan = clip_plan::plan(&stem_speech);
    // Every clipped window has an entry, so one with no word back is `Unheard`, not decided by
    // its neighbours.
    let mut tagged_by_window: BTreeMap<u32, (u32, u32)> = plan
        .pieces
        .iter()
        .map(|piece| (piece.window, (0, 0)))
        .collect();
    let mut clip_ms = 0;
    if !plan.pieces.is_empty() {
        let (audio, offsets) = joined(&plan.pieces, windows)?;
        clip_ms = u64::try_from(audio.len()).unwrap_or(u64::MAX) / SAMPLES_PER_MS;
        let reply = match requested_reply(folder, deepgram, &audio, clip_ms)? {
            Requested::Reply(reply) => reply,
            Requested::Failed(error) => return Ok(Detection::Failed(error)),
            Requested::BudgetSpent { spent_clip_ms } => {
                let settled = SpokenLanguages {
                    windows: english_verdicts(&plan.counted_windows),
                    clip_ms: 0,
                    speech: stem_speech,
                };
                save_record(folder, SPOKEN_LANGUAGE_FILE_NAME, &settled)?;
                return Ok(Detection::BudgetSpent { spent_clip_ms });
            }
        };
        for word in read_tagged_words(&reply)? {
            let mid_ms = whole_ms(f64::midpoint(word.start_s, word.end_s));
            let Some(window) = window_at(&offsets, mid_ms) else {
                continue;
            };
            let counts = tagged_by_window.entry(window).or_default();
            counts.0 += 1;
            counts.1 += u32::from(word.language != ENGLISH_TAG);
        }
    }
    let languages = SpokenLanguages {
        windows: verdicts(&plan.counted_windows, &tagged_by_window),
        clip_ms,
        speech: stem_speech,
    };
    save_record(folder, SPOKEN_LANGUAGE_FILE_NAME, &languages)?;
    Ok(Detection::Heard(languages))
}

/// The detector's speech in every stem window. Each window's samples are dropped once read, so
/// a long call never holds its stems in memory.
fn speech_of_windows(
    windows: &[StemWindow],
    detector: &SpeechDetector,
) -> Result<Vec<StemSpeech>, DesktopJobError> {
    windows
        .iter()
        .map(|window| {
            let samples = lifefs_stt::ogg_opus::read_stem_samples(
                &window.wav_path,
                window.start_sample,
                window.sample_count,
            )?;
            Ok(StemSpeech {
                window: window.window,
                stem: window.stem,
                spans: detector.speech_spans(&samples)?,
            })
        })
        .collect()
}

fn english_verdicts(counted_windows: &[u32]) -> Vec<WindowVerdict> {
    counted_windows
        .iter()
        .map(|window| WindowVerdict {
            window: *window,
            language: WindowLanguage::English,
            evidence: Evidence::BudgetSpent,
        })
        .collect()
}

/// The verdict of every counted window: its own clips, or its nearest clipped windows.
fn verdicts(counted: &[u32], tagged_by_window: &BTreeMap<u32, (u32, u32)>) -> Vec<WindowVerdict> {
    let own: Vec<(u32, WindowVerdict)> = tagged_by_window
        .iter()
        .map(|(window, (tagged, non_english))| {
            (*window, clip_verdict(*window, *tagged, *non_english))
        })
        .collect();
    counted
        .iter()
        .map(|window| {
            own.iter()
                .find(|(clipped, _)| clipped == window)
                .map_or_else(|| neighbour_verdict(*window, &own), |(_, verdict)| *verdict)
        })
        .collect()
}

fn clip_verdict(window: u32, tagged_words: u32, non_english_words: u32) -> WindowVerdict {
    let language = if tagged_words < MIN_TAGGED_WORDS {
        WindowLanguage::Unheard
    } else if f64::from(non_english_words) / f64::from(tagged_words) >= MIN_NON_ENGLISH_SHARE {
        WindowLanguage::NotEnglish
    } else {
        WindowLanguage::English
    };
    WindowVerdict {
        window,
        language,
        evidence: Evidence::Clips {
            tagged_words,
            non_english_words,
        },
    }
}

/// The verdict of a window the budget left without a clip. A call with more than 15 speech
/// windows gets 15 sampled (`clip_plan`). An unsampled window is `NotEnglish` only when the
/// nearest sampled window on each side is `NotEnglish`; otherwise it is heard in the call's
/// language. One not-English neighbour is no evidence for a stretch it does not reach, and audio
/// leaves the Mac only on evidence. A window with no sampled window on either side had no speech
/// worth a clip.
fn neighbour_verdict(window: u32, own: &[(u32, WindowVerdict)]) -> WindowVerdict {
    let before = own.iter().rev().find(|(clipped, _)| *clipped < window);
    let after = own.iter().find(|(clipped, _)| *clipped > window);
    let (language, evidence) = match (before, after) {
        (None, None) => (WindowLanguage::Unheard, Evidence::NoSpeech),
        (Some((_, first)), Some((_, second)))
            if first.language == WindowLanguage::NotEnglish
                && second.language == WindowLanguage::NotEnglish =>
        {
            (WindowLanguage::NotEnglish, Evidence::Neighbours)
        }
        (Some(_), Some(_) | None) | (None, Some(_)) => {
            (WindowLanguage::English, Evidence::Neighbours)
        }
    };
    WindowVerdict {
        window,
        language,
        evidence,
    }
}
