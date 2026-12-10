//! The transcribe step: every window of every stem becomes one `TranscriptWindow` line in the
//! outbox, then one `TranscriptsComplete` line closes the call's transcript.
//!
//! Only a call with no caption line at all is heard (decision 151, `speech_need`). A call with
//! captions writes no window line: its `TranscriptsComplete` line alone closes an empty
//! transcript, so the server keeps the captions as they are. The provider of a call without
//! captions is `transcription.provider`: `local` hears every window on Parakeet alone, and
//! `deepgram` takes the routes below.
//!
//! The call language picks the route (`SpeechRoute`), pinned at the first run. On the Mac,
//! Parakeet hears each window and Deepgram hears a window Parakeet found speech in and put no
//! words to, unless Deepgram does not take the language. For a language Parakeet does not
//! cover, Deepgram hears every window with speech. Deepgram gets the window's
//! speech only: silences over `MAX_KEPT_SILENCE_MS` are cut out, and a window with no speech
//! gets an empty line and no request. So does a window with under 0.5 s of speech.
//!
//! A killed run starts over from the first window. Saved replies in `stt/` answer the windows it
//! already did, and the outbox keeps one row per line id, so no line is written twice. Once the
//! closing line is in the outbox, the step saves its record. `stt/` stays until the purge deletes the
//! call's audio (`delete_job_records`), so a rerun before then sends nothing.
//!
//! The retry rule. A run writes the line of every window it can answer. When a Deepgram request
//! fails, the run asks Deepgram for no later window, still writes the lines Parakeet answers,
//! and ends with that failure and no `TranscriptsComplete`. `failure_event` reads the failure's
//! class: a passing one waits 30 s doubling to 600 s, up to 12 runs; a spent server budget waits
//! for its `Retry-After` and spends no attempt; one only the owner clears (no device token, a
//! refused token, no Deepgram key at the server, a key Deepgram refused) waits for the owner and
//! spends no attempt; a refusal fails the job as `Refused`.
//!
//! A call in English heard on the Mac gets the spoken-language check (decision 120,
//! `spoken_language`). This step hears every window on the call's route and sends no request
//! for the check, so the Parakeet line of every window goes out and `TranscriptsComplete` never
//! waits on Deepgram. The record notes the check as pending. The job's last step,
//! `SpokenLanguage` ([`check_spoken_language_again`]), runs after the archive: it runs the check,
//! Deepgram hears each not-English window in `multi`, both stems, those lines go out as
//! `not_english`, and one `LanguageCheckComplete` line closes the step.

mod language_step;
mod spoken_language;
mod window_run;

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::{CallAudioLine, HeardAs, SourceKind, WindowAudio, WindowSpan};
use lifefs_outbox::{Outbox, PendingUpload};
use lifefs_stt::{DeepgramProxy, SpeechSpan};
use lifefs_stt_local::{Parakeet, SpeechDetector};
use serde::{Deserialize, Serialize};

use crate::call_captions::CallCaptionsClient;
use crate::call_job::JobProgress;
use crate::error::DesktopJobError;
use crate::job::{DesktopJobId, JobStep};
use crate::language::{CallSpeech, pinned_speech};
use crate::queue::ClaimedJob;
use crate::speech_need::{CallHearing, call_hearing};
use crate::stems::{CaptureSpan, StemWindow, call_windows};
use crate::step_record::{TRANSCRIPT_RECORD_FILE_NAME, save_record, saved_record};
pub(crate) use language_step::{check_spoken_language_again, language_check, settle_as_english};
use window_run::{Heard, WindowRun};

/// What a finished transcribe step wrote. No words: the lines are in the outbox.
#[derive(Serialize, Deserialize)]
struct TranscriptRecord {
    windows: u32,
    /// A record written before the check existed reads as settled.
    #[serde(default)]
    spoken_language: LanguageCheck,
}

/// Whether the spoken-language check still owes the call its verdicts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LanguageCheck {
    /// The check ran, or the call is not one it runs for.
    #[default]
    Settled,
    /// The `SpokenLanguage` step owes the call the check: its verdicts and the `multi` lines of
    /// the windows it finds not English.
    Pending,
}

/// What the host gives the transcribe step: its two engines, the server question that decides
/// whether a call is heard, and the settings that name the call language.
pub(crate) struct CallEngines<'host> {
    /// `None` when only the voice detector is installed: then only the Deepgram route runs.
    pub parakeet: Option<&'host Parakeet>,
    pub detector: &'host SpeechDetector,
    /// The host's proxy client. Each call asks a copy set to its own language.
    pub deepgram: &'host DeepgramProxy,
    pub captions: &'host CallCaptionsClient,
    pub desktop_settings: Option<&'host Path>,
}

/// Runs the transcribe step to its end and returns how many window lines the call has: none for
/// a call with captions. A folder that holds the step's record is not transcribed again.
///
/// # Errors
///
/// Returns `CaptionsUnsettled` while the call may still get captions, and `CallCaptions` when
/// the server gives no answer. Returns the first local error at once, or the first Deepgram
/// failure after every other window has its line. `Speech` carries the provider's failure,
/// which decides whether the job is tried again. `LanguageNeedsLocalModel` when the loaded
/// model cannot hear the language, `LanguageNeedsDeepgram` when only Deepgram can and the
/// provider is `local`, and `Outbox` when the outbox does not read.
pub(crate) fn transcribe_call(
    job: &ClaimedJob,
    engines: &CallEngines<'_>,
    outbox: &Outbox,
    capture: &CaptureSpan,
    progress: &JobProgress<'_>,
) -> Result<u32, DesktopJobError> {
    if let Some(record) =
        saved_record::<TranscriptRecord>(&job.folder, TRANSCRIPT_RECORD_FILE_NAME)?
    {
        return Ok(record.windows);
    }
    let windows = call_windows(&job.folder)?;
    let window_count = u32::try_from(windows.len()).unwrap_or(u32::MAX);
    if windows.is_empty() {
        // A video-only call needs no language or route.
        return close_transcript(job, outbox, capture, window_count, LanguageCheck::Settled);
    }
    let provider = match call_hearing(job, engines.captions, outbox, capture, Timestamp::now())? {
        CallHearing::CaptionsOnly => {
            return close_transcript(job, outbox, capture, 0, LanguageCheck::Settled);
        }
        CallHearing::Transcribe { provider } => provider,
    };
    let speech = pinned_speech(
        &job.folder,
        engines.desktop_settings,
        engines.parakeet,
        provider,
    )?;
    log_route(job.job_id, speech);
    let language_check = if spoken_language::is_checked(speech) {
        LanguageCheck::Pending
    } else {
        LanguageCheck::Settled
    };
    let mut run = WindowRun::new(job, engines, speech);
    for (index, window) in (0..).zip(&windows) {
        progress.started(JobStep::Transcribe {
            window: index,
            windows: window_count,
        })?;
        let heard = run.heard(window)?;
        send_window_line(job, outbox, window, heard, HeardAs::CallLanguage)?;
    }
    run.ended()?;
    close_transcript(job, outbox, capture, window_count, language_check)
}

/// Puts the line of a heard window in the outbox. A window that waits for Deepgram has none.
fn send_window_line(
    job: &ClaimedJob,
    outbox: &Outbox,
    window: &StemWindow,
    heard: Heard,
    heard_as: HeardAs,
) -> Result<(), DesktopJobError> {
    match heard {
        Heard::Words {
            provider,
            words,
            speech,
        } => {
            let line = CallAudioLine::TranscriptWindow {
                call_key: job.call_key.clone(),
                stem: stem_writer::core_stem(window.stem),
                window: window.window,
                window_started_at: window.window_started_at,
                provider,
                words,
                audio: Some(window_audio(window.sample_count, &speech)),
                heard_as,
            };
            enqueue_line(outbox, &line, window.window_started_at)
        }
        Heard::AwaitsDeepgram => Ok(()),
    }
}

/// Writes the closing line and saves the step's record. The saved replies stay until the purge
/// removes the call's audio, so a rerun before then pays Deepgram nothing.
fn close_transcript(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture: &CaptureSpan,
    window_count: u32,
    spoken_language: LanguageCheck,
) -> Result<u32, DesktopJobError> {
    // The line's id holds `at`, so a resumed run must compute the same time: the wall time of
    // the capture's end, never the time of the run. A video-only call closes an empty
    // transcript, so the server does not wait for one.
    let complete = CallAudioLine::TranscriptsComplete {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
    };
    enqueue_line(outbox, &complete, capture.ended_at)?;
    let record = TranscriptRecord {
        windows: window_count,
        spoken_language,
    };
    save_record(&job.folder, TRANSCRIPT_RECORD_FILE_NAME, &record)?;
    Ok(window_count)
}

/// `read_stem_samples` gives 16 kHz mono, so a millisecond is 16 samples.
const SAMPLES_PER_MS: u64 = 16;

/// The window's length and its speech, as the `TranscriptWindow` line carries them.
fn window_audio(sample_count: u64, speech: &[SpeechSpan]) -> WindowAudio {
    let ms = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    WindowAudio {
        length_ms: ms(sample_count / SAMPLES_PER_MS),
        speech: speech
            .iter()
            .map(|span| WindowSpan {
                start_ms: ms(span.start_ms),
                end_ms: ms(span.end_ms),
            })
            .collect(),
    }
}

fn log_route(job_id: DesktopJobId, speech: CallSpeech) {
    tracing::info!(
        job.id = job_id.as_i64(),
        stt.language = speech.language.code(),
        stt.route = speech.route.as_str(),
        "the call language picked the speech route"
    );
}

/// Puts the line in the outbox. The outbox keeps one row per `(source, external_id)`, so a line
/// a killed run already wrote stays as it is.
pub(crate) fn enqueue_line(
    outbox: &Outbox,
    line: &CallAudioLine,
    observed_at: Timestamp,
) -> Result<(), DesktopJobError> {
    let body = serde_json::to_string(line).map_err(DesktopJobError::LineJson)?;
    outbox.enqueue(PendingUpload {
        source: SourceKind::CallAudio,
        external_id: line.external_id(),
        stream_key: line.call_key().as_str().to_owned(),
        observed_at,
        body,
    })?;
    Ok(())
}
