//! The log lines of each fragment release step.

use super::kept::kept_name;
use super::{FragmentRelease, FragmentsKept};

pub(super) fn log_step(next: &FragmentRelease) {
    match next {
        FragmentRelease::Released {
            file_count,
            bytes,
            unplaced_segments,
            ..
        } => log_released(next, *file_count, *bytes, unplaced_segments.len()),
        FragmentRelease::Kept { reason, .. } => log_kept(next, *reason),
        FragmentRelease::GaveUp { reason, .. } => log_gave_up(next, *reason),
        FragmentRelease::Purged {
            file_count,
            bytes,
            kept_unplaced_segments,
            ..
        } => log_purged(next, *file_count, *bytes, kept_unplaced_segments.len()),
        FragmentRelease::Held => {}
    }
}

// Each tracing field adds branches to the expansion, so one log line per function keeps
// `log_step` under the cognitive complexity limit.
fn log_kept(next: &FragmentRelease, reason: FragmentsKept) {
    tracing::warn!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        media.fragments_kept = kept_name(reason),
        "kept a finalized call's video fragments"
    );
}

fn log_gave_up(next: &FragmentRelease, reason: FragmentsKept) {
    tracing::warn!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        media.fragments_kept = kept_name(reason),
        "gave up releasing a finalized call's video fragments; they stay until the media purge"
    );
}

fn log_released(next: &FragmentRelease, file_count: u64, bytes: u64, unplaced_count: usize) {
    tracing::info!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        video.fragment_count = file_count,
        media.fragment_bytes_freed = bytes,
        media.unplaced_segment_count = unplaced_count,
        "deleted the video fragments call.mp4 holds"
    );
}

fn log_purged(next: &FragmentRelease, file_count: u64, bytes: u64, kept_count: usize) {
    tracing::info!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        video.fragment_count = file_count,
        media.fragment_bytes_freed = bytes,
        media.unplaced_segment_count = kept_count,
        "the media purge deleted a call's video fragments, all but the kept unplaced segments"
    );
}

/// The purge keeps every segment folder when it cannot tell which `call.mp4` holds.
pub(super) fn log_unplaced_unknown(reason: FragmentsKept) {
    tracing::warn!(
        lifecycle.name = "video_fragments",
        media.fragments_kept = kept_name(reason),
        "the media purge cannot tell which video fragments call.mp4 holds; it keeps every one"
    );
}
