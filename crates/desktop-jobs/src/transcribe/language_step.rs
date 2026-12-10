//! The `SpokenLanguage` step, the call job's last: it runs the spoken-language check the
//! transcribe step left pending (decision 120), sends each window it finds not English as heard
//! by Deepgram in `multi`, and ends with one `LanguageCheckComplete` line. The server queues the
//! call's transcript again on that line alone, so the step costs one revision however many
//! windows it sent.
//!
//! The check is optional. When a failure of the check itself ends the job, as a Deepgram outage
//! that spends the job's runs does, [`settle_as_english`] settles it as English and the job ends
//! `Done`, so the media purge goes ahead (decision 125). A wait for a server Deepgram key
//! settles it too: the owner may run with none. A failure before the check, in the step
//! start or the folder repair, settles nothing.

use std::path::Path;

use lifefs_core::{CallAudioLine, HeardAs};
use lifefs_outbox::Outbox;

use super::spoken_language::{self, Detection, SpokenLanguages, WindowEngine, engine_for};
use super::window_run::WindowRun;
use super::{CallEngines, LanguageCheck, TranscriptRecord, enqueue_line, send_window_line};
use crate::error::DesktopJobError;
use crate::job::{DesktopJobId, JobStep};
use crate::language::{CallSpeech, saved_speech};
use crate::queue::ClaimedJob;
use crate::speech_need::provider_now;
use crate::stems::{CaptureSpan, StemWindow, call_windows};
use crate::step_record::{TRANSCRIPT_RECORD_FILE_NAME, save_record, saved_record};

/// Runs the check the transcribe step left pending, and sends each window it finds not English
/// as heard by Deepgram in `multi`. The server merges those lines over the window's local words.
/// A call with no pending check is left as it is.
///
/// # Errors
///
/// `Speech` when the check or a window's request fails, which decides whether the job is tried
/// again; a local error at once.
pub(crate) fn check_spoken_language_again(
    job: &ClaimedJob,
    engines: &CallEngines<'_>,
    outbox: &Outbox,
    capture: &CaptureSpan,
) -> Result<(), DesktopJobError> {
    let Some(record) = saved_record::<TranscriptRecord>(&job.folder, TRANSCRIPT_RECORD_FILE_NAME)?
    else {
        return Ok(());
    };
    match record.spoken_language {
        LanguageCheck::Settled => return Ok(()),
        LanguageCheck::Pending => {}
    }
    let windows = call_windows(&job.folder)?;
    // Under `local` the route is `OnMacOnly`, which the check does not run for.
    let provider = provider_now(job, engines.captions, capture)?;
    // The transcribe step pinned the route before it left the check pending.
    let speech = saved_speech(&job.folder, engines.parakeet, provider)?.ok_or_else(|| {
        DesktopJobError::LanguagePinMissing {
            folder: job.folder.clone(),
        }
    })?;
    let detection = spoken_language::detected(
        &job.folder,
        speech,
        &windows,
        engines.detector,
        engines.deepgram,
    )?;
    match detection {
        Detection::Heard(languages) => {
            log_detected(job.job_id, &languages);
            send_not_english_windows(job, engines, outbox, speech, &windows, &languages)?;
        }
        Detection::BudgetSpent { spent_clip_ms } => log_budget_spent(job.job_id, spent_clip_ms),
        Detection::Failed(error) => return Err(DesktopJobError::Speech(error)),
        // A record from a call the check does not run for: nothing is owed.
        Detection::NotApplicable => {}
    }
    close_language_check(job, outbox, capture, record)
}

/// Settles a pending check as English after `error`, which ends the job, with one warning. The
/// windows it heard in `multi` before the failure keep their lines; every other window stays
/// English. The closing line still goes out, so the server merges those lines once.
///
/// # Errors
///
/// A record that does not read or write, or an outbox write that fails.
pub(crate) fn settle_as_english(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture: &CaptureSpan,
    error: &DesktopJobError,
) -> Result<(), DesktopJobError> {
    let Some(record) = saved_record::<TranscriptRecord>(&job.folder, TRANSCRIPT_RECORD_FILE_NAME)?
    else {
        return Ok(());
    };
    match record.spoken_language {
        LanguageCheck::Settled => return Ok(()),
        LanguageCheck::Pending => {}
    }
    log_settled_english(job.job_id, error);
    close_language_check(job, outbox, capture, record)
}

/// Sends the `multi` line of every window `languages` marks not English.
fn send_not_english_windows(
    job: &ClaimedJob,
    engines: &CallEngines<'_>,
    outbox: &Outbox,
    speech: CallSpeech,
    windows: &[StemWindow],
    languages: &SpokenLanguages,
) -> Result<(), DesktopJobError> {
    let mut run = WindowRun::new(job, engines, speech);
    for window in windows {
        match engine_for(languages.of(window.window)) {
            WindowEngine::DeepgramMulti => {
                let heard = run.heard_in_multi(window, languages.speech_of(window))?;
                send_window_line(job, outbox, window, heard, HeardAs::NotEnglish)?;
            }
            WindowEngine::CallRoute => {}
        }
    }
    run.ended()
}

/// Writes the closing line, then settles the record. The line goes
/// first: a run killed before the record is saved checks again and writes the same line id,
/// which the outbox keeps once.
fn close_language_check(
    job: &ClaimedJob,
    outbox: &Outbox,
    capture: &CaptureSpan,
    mut record: TranscriptRecord,
) -> Result<(), DesktopJobError> {
    // The id holds `at`, so every run of the step must compute the same time: the capture's end.
    let complete = CallAudioLine::LanguageCheckComplete {
        call_key: job.call_key.clone(),
        at: capture.ended_at,
    };
    enqueue_line(outbox, &complete, capture.ended_at)?;
    record.spoken_language = LanguageCheck::Settled;
    // The saved replies stay until the purge, like the transcribe step's.
    save_record(&job.folder, TRANSCRIPT_RECORD_FILE_NAME, &record)
}

/// Whether the call's transcribe record holds a pending spoken-language check. `Settled` when
/// the step has no record yet: its own failure ends the run first.
///
/// # Errors
///
/// A record that does not read.
pub(crate) fn language_check(folder: &Path) -> Result<LanguageCheck, DesktopJobError> {
    Ok(
        saved_record::<TranscriptRecord>(folder, TRANSCRIPT_RECORD_FILE_NAME)?
            .map_or(LanguageCheck::Settled, |record| record.spoken_language),
    )
}

// One tracing macro per function: with `tracing/log` on, each macro adds enough branches to push
// a caller over the cognitive complexity limit.
fn log_detected(job_id: DesktopJobId, languages: &SpokenLanguages) {
    tracing::info!(
        job.id = job_id.as_i64(),
        stt.not_english_windows = languages.not_english_count(),
        stt.clip_ms = languages.clip_ms,
        "the spoken-language check heard the call"
    );
}

fn log_settled_english(job_id: DesktopJobId, error: &DesktopJobError) {
    tracing::warn!(
        job.id = job_id.as_i64(),
        job.step = JobStep::SpokenLanguage.as_str(),
        error.kind = error.kind(),
        "the spoken-language check cannot run again; the call is settled as English"
    );
}

fn log_budget_spent(job_id: DesktopJobId, spent_clip_ms: u64) {
    tracing::warn!(
        job.id = job_id.as_i64(),
        stt.clip_ms = spent_clip_ms,
        "the call's detection requests spent the clip budget; every window stays English"
    );
}
