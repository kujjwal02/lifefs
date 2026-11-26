//! The spoken-language check of a call whose language is English (decision 120). Clips of the
//! call's speech (`clip_plan`, at most 120 s) go to Deepgram in `multi`, which tags each word
//! with its language. A window whose clips are mostly not English is heard by Deepgram in
//! `multi`; every other window stays on the Mac's model, so its audio never leaves the Mac. From
//! mc `transcribe/requests.rs` (`language_check`, 20 % share), per window instead of per call.
//!
//! The verdicts are pinned in the call folder, so a resumed run spends no second check. A
//! failed request is no failure of the transcribe step: every window is then heard on the Mac,
//! and a later step checks again.

mod clip_plan;

use std::collections::BTreeMap;
use std::path::Path;

use lifefs_settings::CallLanguage;
use lifefs_stt::{
    DEEPGRAM_MULTI_LANGUAGE, DeepgramProxy, ReplyCache, ReplyCacheKey, SpeechToText as _, SttError,
    read_tagged_words,
};
use lifefs_stt_local::SpeechDetector;
use serde::{Deserialize, Serialize};

use crate::error::DesktopJobError;
use crate::language::{CallSpeech, SpeechRoute};
use crate::stems::StemWindow;
use crate::step_record::{REPLY_FOLDER_NAME, save_record, saved_record};
use clip_plan::{ClipPiece, StemSpeech};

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
    /// nearest clipped windows decided.
    Neighbours,
    /// Too little speech to check.
    NoSpeech,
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
}

impl SpokenLanguages {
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
    let mut stem_speech = Vec::new();
    let mut samples_of = BTreeMap::new();
    for window in windows {
        let samples = lifefs_stt::ogg_opus::read_stem_samples(
            &window.wav_path,
            window.start_sample,
            window.sample_count,
        )?;
        stem_speech.push(StemSpeech {
            window: window.window,
            stem: window.stem,
            spans: detector.speech_spans(&samples)?,
        });
        samples_of.insert((window.window, stem_key(window.stem)), samples);
    }
    let plan = clip_plan::plan(&stem_speech);
    let mut tagged_by_window: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    if !plan.pieces.is_empty() {
        let (audio, offsets) = joined(&plan.pieces, &samples_of);
        let multi = deepgram.in_language(DEEPGRAM_MULTI_LANGUAGE);
        let reply = match tagged_reply(&multi, folder, &audio) {
            Ok(reply) => reply,
            Err(DesktopJobError::Speech(error)) => return Ok(Detection::Failed(error)),
            Err(error) => return Err(error),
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
    let languages = verdicts(&plan.counted_windows, &tagged_by_window);
    save_record(folder, SPOKEN_LANGUAGE_FILE_NAME, &languages)?;
    Ok(Detection::Heard(languages))
}

/// A `BTreeMap` key for a stem.
const fn stem_key(stem: stem_timing::Stem) -> u8 {
    match stem {
        stem_timing::Stem::Mic => 0,
        stem_timing::Stem::Remote => 1,
    }
}

/// Where one piece sits in the joined audio, in ms.
struct PieceOffset {
    window: u32,
    from_ms: u64,
    to_ms: u64,
}

/// The pieces' samples in order, each followed by `GAP_MS` of silence, and where each sits.
fn joined(
    pieces: &[ClipPiece],
    samples_of: &BTreeMap<(u32, u8), Vec<i16>>,
) -> (Vec<i16>, Vec<PieceOffset>) {
    let mut audio = Vec::new();
    let mut offsets = Vec::new();
    let as_index = |ms: u64| usize::try_from(ms * SAMPLES_PER_MS).unwrap_or(usize::MAX);
    for piece in pieces {
        let Some(samples) = samples_of.get(&(piece.window, stem_key(piece.stem))) else {
            continue;
        };
        let Some(piece_samples) = samples.get(as_index(piece.start_ms)..as_index(piece.end_ms))
        else {
            continue;
        };
        let from_ms = u64::try_from(audio.len()).unwrap_or(u64::MAX) / SAMPLES_PER_MS;
        audio.extend_from_slice(piece_samples);
        let to_ms = u64::try_from(audio.len()).unwrap_or(u64::MAX) / SAMPLES_PER_MS;
        audio.resize(audio.len() + as_index(clip_plan::GAP_MS), 0);
        offsets.push(PieceOffset {
            window: piece.window,
            from_ms,
            to_ms,
        });
    }
    (audio, offsets)
}

fn window_at(offsets: &[PieceOffset], ms: u64) -> Option<u32> {
    offsets
        .iter()
        .find(|offset| offset.from_ms <= ms && ms < offset.to_ms)
        .map(|offset| offset.window)
}

/// The verdict of every counted window: its own clips, or its nearest clipped windows.
fn verdicts(counted: &[u32], tagged_by_window: &BTreeMap<u32, (u32, u32)>) -> SpokenLanguages {
    let own: Vec<(u32, WindowVerdict)> = tagged_by_window
        .iter()
        .map(|(window, (tagged, non_english))| {
            (*window, clip_verdict(*window, *tagged, *non_english))
        })
        .collect();
    let windows = counted
        .iter()
        .map(|window| {
            own.iter()
                .find(|(clipped, _)| clipped == window)
                .map_or_else(|| neighbour_verdict(*window, &own), |(_, verdict)| *verdict)
        })
        .collect();
    SpokenLanguages { windows }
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

/// `NotEnglish` when either nearest clipped window is, else `English`. A window with no clip
/// and no clipped neighbour had no speech worth a clip.
fn neighbour_verdict(window: u32, own: &[(u32, WindowVerdict)]) -> WindowVerdict {
    let before = own.iter().rev().find(|(clipped, _)| *clipped < window);
    let after = own.iter().find(|(clipped, _)| *clipped > window);
    let (language, evidence) = match (before, after) {
        (None, None) => (WindowLanguage::Unheard, Evidence::NoSpeech),
        (Some((_, near)), None) | (None, Some((_, near))) => {
            (heard_as(near.language), Evidence::Neighbours)
        }
        (Some((_, first)), Some((_, second))) => {
            let either_not_english =
                [first.language, second.language].contains(&WindowLanguage::NotEnglish);
            let language = if either_not_english {
                WindowLanguage::NotEnglish
            } else {
                WindowLanguage::English
            };
            (language, Evidence::Neighbours)
        }
    };
    WindowVerdict {
        window,
        language,
        evidence,
    }
}

/// A neighbour's verdict as a window without clips takes it.
const fn heard_as(language: WindowLanguage) -> WindowLanguage {
    match language {
        WindowLanguage::NotEnglish => WindowLanguage::NotEnglish,
        WindowLanguage::English | WindowLanguage::Unheard => WindowLanguage::English,
    }
}

/// The reply to `samples` in `multi`, from a saved reply when one answers the same request.
fn tagged_reply(
    multi: &DeepgramProxy,
    folder: &Path,
    samples: &[i16],
) -> Result<serde_json::Value, DesktopJobError> {
    let key = ReplyCacheKey::of(multi, samples);
    let cache = ReplyCache::at(folder.join(REPLY_FOLDER_NAME));
    if let Some(reply) = cache.saved(&key)?
        && read_tagged_words(&reply).is_ok()
    {
        return Ok(reply);
    }
    let audio = multi.encode(samples)?;
    let reply = multi.transcribe(&audio)?;
    // A reply saved unread would pass for a cache hit and fail every later run.
    read_tagged_words(&reply)?;
    cache.save(&key, &reply)?;
    Ok(reply)
}

fn whole_ms(seconds: f64) -> u64 {
    let ms = (seconds * 1_000.0).round().max(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to zero or more above; a call is far shorter than 2^64 ms"
    )]
    let whole_ms = ms as u64;
    whole_ms
}
