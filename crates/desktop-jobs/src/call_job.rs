//! One call folder's job: repair, speech-to-text, finalize, diarise, then the archive when it is
//! on.
//!
//! Each step leaves its output in the call folder (`stt/`, `media-manifest.json`,
//! `diarization.json`, `archive-receipt.json`) and the outbox keeps one row per line id. A job
//! that runs again, after a kill or a failure, repeats no finished step and writes no line twice.
//!
//! The repair runs before anything reads the stems: it rewrites `audio.json` and the WAV headers
//! a dead writer left open, and every line id holds the capture's end time. A run that starts
//! over then reads the same end time and writes the same ids.
//!
//! Speech-to-text runs before the mux and a failed step does not stop the steps that do not need
//! its output: a call whose mux fails still gets its transcript and its speakers, and a finalized
//! call is archived whatever the transcript or the speakers did. The job then ends with the first
//! failure, so the queue's retry rule and `requeue_failed` run the rest later.

use lifefs_outbox::Outbox;
use lifefs_stt::DeepgramProxy;
use lifefs_stt_local::Parakeet;

use crate::archive_step::archive_finalized_call;
use crate::diarize_step::diarize_call;
use crate::drive_grant::DriveGrantClient;
use crate::error::DesktopJobError;
use crate::finalize_step::finalize_call;
use crate::queue::{ClaimedJob, DesktopJobQueue};
use crate::speaker_models::{SpeakerModels, SpeakerStep};
use crate::stems::capture_span;
use crate::transcribe::run_call_media;

/// Runs every step of the job and returns what the diarise step did: a Mac with no diarise
/// models skips that step, and its job is done.
///
/// # Errors
///
/// Returns `Finalize(Recording)` or `Finalize(Busy)` before any line is written, while a capture
/// or another finalize run holds the folder. Otherwise the first failure in step order, after
/// every step that could run has run. `Speech` carries the provider's failure, which decides
/// whether the job is tried again.
pub fn run_call_job(
    job: &ClaimedJob,
    parakeet: &Parakeet,
    deepgram: &DeepgramProxy,
    outbox: &Outbox,
    speaker_models: &mut SpeakerModels,
    drive_grants: &DriveGrantClient,
    queue: &DesktopJobQueue,
) -> Result<SpeakerStep, DesktopJobError> {
    call_finalize::repair_call_folder(&job.folder)?;
    // Every later line's id holds the capture's end time, so a folder with no stamped audio
    // has no line to write.
    let capture = capture_span(&job.folder)?;
    let transcribed = run_call_media(job, parakeet, deepgram, outbox);
    let finalized = finalize_call(job, outbox, capture.ended_at);
    let diarized = diarize_call(job, speaker_models, outbox, &capture);
    // The archive needs the manifest alone, so a call with no speakers is still archived.
    let archived = match &finalized {
        Ok(manifest) => {
            archive_finalized_call(job, manifest, drive_grants, queue, outbox, &capture)
        }
        // Nothing to archive. The finalize failure is returned below.
        Err(_) => Ok(()),
    };
    transcribed?;
    finalized?;
    let speaker_step = diarized?;
    archived?;
    Ok(speaker_step)
}
