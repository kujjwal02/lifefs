//! Finalize: after a call, one `call.mp4` in its call folder, with the video segments as one
//! track and the mic and remote stems mixed into one AAC track, each at its place in time. A
//! call with no video gets a `call.mp4` with the mix alone. The one input this crate deletes is
//! a video fragment `call.mp4` holds, in `fragment_release`, about an hour after the finalize;
//! the media purge deletes the fragments through `purge_fragments`.
//!
//! The repair is the one write to the originals. Before a run reads the folder, it closes what a
//! dead writer left open: it rewrites WAV headers to the length on disk, cuts a partial trailing
//! sample, and rewrites `audio.json` and `video.json` to match. The stem samples and the video
//! fragments are otherwise left as they are.
//!
//! Before the mix and before speech-to-text, `clean_mic_stems` writes a derived clean copy of
//! each mic stem, with the far end's echo cancelled and the noise suppressed (`clean_mic`). The
//! mix and the job's stem readers take it in place of the raw mic stem while it is fresh.
//!
//! Placing and mixing are portable, in `plan` and `mix`, so a Windows capture can reuse them.
//! Writing the MP4 is macOS only, in `mac`, through `AVFoundation`: the video passes through as it
//! was encoded, and only the mix is encoded.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use lifefs_core::call_media::MediaManifest;

use crate::outcome::FinalizeOutcome;

mod clean_mic;
mod fragment_release;
mod held;
#[cfg(target_os = "macos")]
mod mac;
mod media_manifest;
pub mod mix;
mod outcome;
pub mod plan;
mod record;

pub use clean_mic::{clean_mic_stems, delete_clean_mic_stems, stem_file_to_read};
pub use fragment_release::{
    CallFilePlacement, FragmentPurgeError, HeldFragments, PurgedCallRefusal, UnplacedVideo,
    held_fragments, is_purged_already, is_release_pass_due, purge_fragments,
    purge_purged_call_fragments, release_fragments,
};
pub use held::{has_media_newer_than_call_file, hold_folder};
pub use outcome::{InputTrack, SkipReason, SkippedInput};
pub use plan::{
    CallTimeline, PartStart, PlacedPart, PlacedStem, StemChunk, VideoPartInput, plan, plan_folder,
};
pub use record::{FINALIZE_RECORD_FILE_NAME, needs_finalize};
pub use stem_writer::HeldFolder;

/// The call's playable file, in its call folder.
pub const OUTPUT_FILE_NAME: &str = "call.mp4";

/// The file being written, renamed to `call.mp4` once complete.
const PARTIAL_FILE_NAME: &str = ".call.partial.mp4";

/// Each video part joined into one fragmented MP4 while it is read: `.finalize-SSS-P.mp4`.
const JOINED_PART_PREFIX: &str = ".finalize-";

/// The mix as AAC. The stems are 16 kHz mono, which carries speech up to 8 kHz; AAC-LC at this
/// rate tops out near 48 kbps, so a higher rate would buy nothing.
pub const MIX_BIT_RATE_BPS: u32 = 48_000;

/// A finalize that runs this long hangs: a two-hour call takes about two minutes, plus up to five
/// waiting for another run on the same folder.
const FINALIZE_LIMIT: Duration = Duration::from_mins(20);

#[derive(Debug, thiserror::Error)]
pub enum FinalizeError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Audio(#[from] stem_writer::StemWriterError),
    #[error(transparent)]
    Video(#[from] video_capture::VideoWriterError),
    #[error("could not write {}: {message}", path.display())]
    Mp4Write { path: PathBuf, message: String },
    #[error("{} could not be read as video: {message}", path.display())]
    PartRead { path: PathBuf, message: String },
    #[error("{} is not a finalize record: {source}", path.display())]
    Record {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    /// The echo canceller refused its settings or a frame.
    #[error("could not clean the mic stem into {}: {message}", path.display())]
    CleanMic { path: PathBuf, message: String },
    #[error("call.mp4 is written through AVFoundation, which only macOS has")]
    Unsupported,
    #[error("another reader of the call folder held it for the whole wait")]
    Busy,
    #[error("a capture process still records in the call folder")]
    Recording,
    #[error("the call folder holds no video segment and no stem that can be placed")]
    NoMedia,
    /// The audio manifest names a stem file whose name is no plain path in the call folder.
    #[error(transparent)]
    MediaPath(#[from] lifefs_core::MediaPathError),
    /// A user Stop's cut did not end the stems. Nothing may read them until it does.
    #[error("a user Stop's cut did not end the stems: {0}")]
    StemCut(#[source] stem_writer::StemWriterError),
    /// A user Stop's cut did not end the video. Nothing may read it until it does.
    #[error("a user Stop's cut did not end the video: {0}")]
    VideoCut(#[source] video_capture::VideoWriterError),
    /// The run passed `FINALIZE_LIMIT` and its thread still writes in the folder. A mux inside
    /// `AVFoundation` cannot be cancelled, so the process that ran it exits once it has stored
    /// the failure, as mc killed its helper.
    #[error("the run passed its 20 minute limit and still runs")]
    TimedOut,
}

/// Repairs what a dead writer left open, then writes `call.mp4` from every closed or recovered
/// segment and returns the manifest of the folder's media. The previous `call.mp4`, if any,
/// stays until the new one is complete. Each run that reaches the media writes the folder's
/// finalize record, a failed one too. No stem and no video fragment is deleted.
///
/// # Errors
///
/// `Recording` while a capture writes the folder, `NoMedia` when nothing can be placed, and
/// `StemCut` or `VideoCut` when a held cut did not run. Any other error is a failed run, kept in
/// the finalize record. `TimedOut` is one too, and the caller's process must then exit.
pub fn finalize_folder(held: &HeldFolder) -> Result<MediaManifest, FinalizeError> {
    let folder = held.folder();
    match finalize_within_limit(folder) {
        Ok(manifest) => Ok(manifest),
        Err(FinalizeError::Recording) => Err(FinalizeError::Recording),
        Err(FinalizeError::NoMedia) => Err(FinalizeError::NoMedia),
        // A cut that did not run is a wait for the owner, not a failed run: no record.
        Err(error @ (FinalizeError::StemCut(_) | FinalizeError::VideoCut(_))) => Err(error),
        Err(error) => {
            let outcome = FinalizeOutcome::Failed {
                message: error.to_string(),
            };
            // Any manifest that can be stamped gets the failure, so the launch run does not
            // meet the same early error at every launch.
            if let Ok(inputs) = record::InputStamp::read(folder)
                && let Err(cleanup) = record::write_finished(folder, &inputs, &outcome)
            {
                log_cleanup_failed("finalize.failure_record_not_written", &cleanup);
            }
            // A hung run still writes in the folder; the next run removes its stray files first.
            let is_run_alive = matches!(error, FinalizeError::TimedOut);
            if !is_run_alive && let Err(cleanup) = remove_stray_files(folder) {
                log_cleanup_failed("finalize.stray_files_not_removed", &cleanup);
            }
            // The run's own error says why the call has no `call.mp4`; a cleanup error after it
            // must not take its place.
            Err(error)
        }
    }
}

/// Runs `finalize_locked` on its own thread so the caller can give up at `FINALIZE_LIMIT`. The
/// caller keeps the folder hold. A panic on the thread is raised again here, for the caller's
/// panic handling.
fn finalize_within_limit(folder: &Path) -> Result<MediaManifest, FinalizeError> {
    let (finished_sender, finished) = mpsc::sync_channel(1);
    let run_folder = folder.to_owned();
    let span = tracing::Span::current();
    let runner = std::thread::Builder::new()
        .name("call-finalize".to_owned())
        .spawn(move || {
            let _entered = span.entered();
            // The receiver is gone after a timeout; the late outcome has no reader.
            finished_sender.send(finalize_locked(&run_folder)).ok();
        })
        .map_err(|source| FinalizeError::Io {
            path: folder.to_owned(),
            source,
        })?;
    match finished.recv_timeout(FINALIZE_LIMIT) {
        Ok(outcome) => {
            // The thread has sent its last value; this only collects it.
            runner.join().ok();
            outcome
        }
        Err(mpsc::RecvTimeoutError::Timeout) => Err(FinalizeError::TimedOut),
        Err(mpsc::RecvTimeoutError::Disconnected) => match runner.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => Err(FinalizeError::Io {
                path: folder.to_owned(),
                source: std::io::Error::other("the finalize thread ended with no outcome"),
            }),
        },
    }
}

/// A failed cleanup after a failed run. The next run removes stray files first and writes the
/// record again, so the cleanup error is logged and the run's own error is returned.
fn log_cleanup_failed(event: &'static str, cleanup: &FinalizeError) {
    tracing::warn!(
        error.kind = event,
        exception.message = %cleanup,
        "a cleanup after a failed finalize run failed"
    );
}

/// Repairs what a dead writer left open and runs the user Stops' cuts held for the folder, and
/// writes nothing else. A caller that reads the stems before `finalize_folder` calls this first:
/// the repair rewrites `audio.json`, `video.json` and the WAV headers, so a stem's length is
/// stable only after it, and the cuts leave no media from after a Stop. A repaired folder is
/// left as it is by a second call, so a reader calls it again before each read, to run a cut
/// held since.
///
/// # Errors
///
/// `Recording` while a capture writes the folder, `StemCut` or `VideoCut` when a held cut did not
/// run, or the repair's own error.
pub fn repair_call_folder(held: &HeldFolder) -> Result<(), FinalizeError> {
    if repair(held.folder())? {
        Ok(())
    } else {
        Err(FinalizeError::Recording)
    }
}

/// The run under the folder lock. The caller records an error as a failed run.
fn finalize_locked(folder: &Path) -> Result<MediaManifest, FinalizeError> {
    remove_stray_files(folder)?;
    if !repair(folder)? {
        return Err(FinalizeError::Recording);
    }
    // After repair, which rewrites the manifests it fixes.
    let inputs = record::InputStamp::read(folder)?;
    record::write_started(folder, &inputs)?;
    // A Stop's cut the repair just ran makes its clean mic stems due; the mix gets them made
    // again. A fresh one is left as it is.
    clean_mic::clean_repaired_folder(folder)?;
    let mut timeline = plan_folder(folder)?;
    clean_mic::mix_clean_mic(folder, &mut timeline)?;
    let video = media_manifest::video_presence(folder, &timeline)?;
    let outcome = write_timeline(folder, &timeline)?;
    record::write_finished(folder, &inputs, &outcome)?;
    match outcome {
        FinalizeOutcome::Written(summary) => {
            media_manifest::media_manifest(folder, &summary, video)
        }
        FinalizeOutcome::NoMedia { .. } => Err(FinalizeError::NoMedia),
        FinalizeOutcome::Failed { message } => Err(FinalizeError::Mp4Write {
            path: folder.join(OUTPUT_FILE_NAME),
            message,
        }),
    }
}

/// Repairs the folder, then runs its held cuts (decision 104). False while a capture process
/// holds the folder.
fn repair(folder: &Path) -> Result<bool, FinalizeError> {
    let audio_repair = stem_writer::repair_folder(folder)?;
    let video_repair = video_capture::repair_folder(folder)?;
    if matches!(audio_repair, stem_writer::FolderRepair::Busy)
        || matches!(video_repair, video_capture::VideoFolderRepair::Busy)
    {
        return Ok(false);
    }
    let stem_cut = stem_writer::run_held_cuts(folder).map_err(FinalizeError::StemCut)?;
    let video_cut = video_capture::run_held_cuts(folder).map_err(FinalizeError::VideoCut)?;
    Ok(!matches!(stem_cut, stem_writer::FolderCut::Busy)
        && !matches!(video_cut, video_capture::VideoFolderCut::Busy))
}

/// A timeline with stems and no video is written too, as a `call.mp4` with the mix alone.
fn write_timeline(
    folder: &Path,
    timeline: &CallTimeline,
) -> Result<FinalizeOutcome, FinalizeError> {
    let is_empty = timeline.parts.is_empty() && timeline.stems.is_empty();
    if is_empty || timeline.started_at.is_none() {
        return Ok(FinalizeOutcome::NoMedia {
            skipped: timeline.skipped.clone(),
        });
    }
    // The platform writer returns the file only; the outcome is stated here on every OS.
    write_mp4(folder, timeline).map(FinalizeOutcome::Written)
}

/// What a run killed mid-write left: the partial file and joined parts.
fn remove_stray_files(folder: &Path) -> Result<(), FinalizeError> {
    let io_error = |source| FinalizeError::Io {
        path: folder.to_owned(),
        source,
    };
    for entry in std::fs::read_dir(folder).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_stray_name(&name) {
            remove_if_present(&entry.path())?;
        }
    }
    Ok(())
}

/// The partial file and the joined parts a killed run leaves.
pub(crate) fn is_stray_name(name: &str) -> bool {
    name == PARTIAL_FILE_NAME
        || (name.starts_with(JOINED_PART_PREFIX)
            && Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "mp4"))
}

pub(crate) fn remove_if_present(path: &Path) -> Result<(), FinalizeError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(FinalizeError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(target_os = "macos")]
fn write_mp4(folder: &Path, timeline: &CallTimeline) -> Result<outcome::Mp4Summary, FinalizeError> {
    let output = folder.join(OUTPUT_FILE_NAME);
    let written = mac::write_call_mp4(folder, &output, timeline)?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "call lengths stay far below 2^52 ns"
    )]
    let length_ms = written.length_ns as f64 / 1e6;
    Ok(outcome::Mp4Summary {
        file: output,
        length_ms,
        skipped: timeline.skipped.clone(),
        written_video: written.video_parts,
    })
}

#[cfg(not(target_os = "macos"))]
fn write_mp4(
    _folder: &Path,
    _timeline: &CallTimeline,
) -> Result<outcome::Mp4Summary, FinalizeError> {
    Err(FinalizeError::Unsupported)
}
