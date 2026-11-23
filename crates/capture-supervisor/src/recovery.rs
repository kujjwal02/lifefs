//! What an app that died mid-call left behind, settled before the first capture starts.

use std::path::Path;

use jiff::Timestamp;
use lifefs_core::CallAudioLine;
use lifefs_outbox::Outbox;

use crate::lines::store_line;
use crate::segments::{EndLine, SegmentStore, UnendedCapture};
use crate::stop_cut::{CutHold, run_cut};

/// Ends the segment rows no helper will close, writes each owed `capture_ended` and runs each
/// owed Stop's cut. No helper of this app runs yet, so every row that is not final belongs to a
/// helper that is gone. The call job the app queues at launch repairs the folders.
pub(crate) fn recover(segments: &SegmentStore, outbox: &Outbox) {
    match segments.interrupt_unfinished() {
        Ok(folders) if folders.is_empty() => {}
        Ok(folders) => log_rows_interrupted(folders.len()),
        Err(error) => log_recovery_failed(&error, "unfinished segment rows were not ended"),
    }
    match segments.unended_captures() {
        Ok(unended) => {
            for capture in unended {
                write_owed_end(segments, outbox, &capture);
            }
        }
        Err(error) => log_recovery_failed(&error, "owed end lines were not read"),
    }
    match segments.held_cuts() {
        Ok(cuts) => {
            for (folder, at) in cuts {
                run_cut(segments, &folder, at, CutHold::Release);
            }
        }
        Err(error) => log_recovery_failed(&error, "owed Stop cuts were not read"),
    }
}

fn write_owed_end(segments: &SegmentStore, outbox: &Outbox, capture: &UnendedCapture) {
    let Some(at) = owed_end_time(segments, capture) else {
        return;
    };
    let line = CallAudioLine::CaptureEnded {
        call_key: capture.call_key.clone(),
        at,
    };
    if store_line(outbox, &capture.call_key, &line).is_err() {
        return;
    }
    match segments.note_end_line_stored(&capture.folder) {
        Ok(()) => tracing::info!("an owed capture end line was stored"),
        Err(error) => log_recovery_failed(&error, "a stored end line was not recorded"),
    }
}

/// The time the owed line carries, or `None` when no line is owed.
fn owed_end_time(segments: &SegmentStore, capture: &UnendedCapture) -> Option<Timestamp> {
    match capture.end {
        EndLine::Owed { at } => Some(at),
        // The app died while the capture ran: it ended with the last sample on disk.
        EndLine::Running => {
            let last_sample_at = last_write_time(&capture.folder).unwrap_or_else(Timestamp::now);
            match segments.note_capture_ended(&capture.folder, last_sample_at) {
                Ok(owed_at) => Some(owed_at.unwrap_or(last_sample_at)),
                Err(error) => {
                    log_recovery_failed(&error, "an end line was not recorded");
                    None
                }
            }
        }
        EndLine::Written => None,
    }
}

fn log_rows_interrupted(folder_count: usize) {
    tracing::warn!(
        file.directory_count = folder_count,
        "segment rows of a capture the app did not stop were ended"
    );
}

fn log_recovery_failed(error: &rusqlite::Error, what: &'static str) {
    tracing::warn!(exception.message = %error, "{what}");
}

/// When a stem file of the folder last changed: the writer's last flush. Read before the launch
/// job repairs the folder, since a repair rewrites the headers.
fn last_write_time(folder: &Path) -> Option<Timestamp> {
    let newest = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "wav")
        })
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()?;
    Timestamp::try_from(newest).ok()
}
