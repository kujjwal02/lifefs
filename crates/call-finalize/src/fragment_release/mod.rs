//! The release of a finalized call folder's video fragments: the `NNN-video` files that
//! `call.mp4` was joined from. They go about an hour after the finalize run that wrote
//! `call.mp4`, with no Drive copy needed, since `call.mp4` holds every frame of them. mc did the
//! same (`call-finalize/src/purge.rs`, `delete_finalized_fragments`, at mc `9ea7e3a`).
//!
//! [`FragmentRelease`] is the folder's fragment lifecycle and [`step`] the only way it changes.
//! It lives in the folder's `video-fragments.json`, apart from `CallMedia`: that lifecycle
//! tracks the media manifest's files and their Drive copy, and no manifest of a call lifefs
//! recorded lists a fragment, so the server has nothing to track here.
//!
//! [`release_fragments`] deletes a file only when every check in [`check`] holds, and keeps
//! every file of a segment that `call.mp4` does not fully hold. On any doubt it keeps the
//! fragments and steps to [`FragmentRelease::Kept`] with the reason. The `MAX_KEPT_TRIES`-th
//! kept pass steps to [`FragmentRelease::GaveUp`], and no pass runs after it. The fragments
//! then stay until the media purge; only the log says so.
//!
//! [`purge_fragments`] is the media purge's delete of every fragment, held by `call.mp4` or
//! not: the purge deletes the call's video, and a fragment is video.

mod check;
mod delete;
mod purge;

pub use purge::{FragmentPurgeError, purge_fragments};

use std::path::Path;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::MediaManifest;
use serde::{Deserialize, Serialize};
use stem_writer::HeldFolder;

use crate::FinalizeError;
use crate::record::write_json_atomically;

/// The folder's fragment lifecycle record.
const FRAGMENT_RECORD_FILE_NAME: &str = "video-fragments.json";

/// Raised when the layout changes in a way an older reader would misread. A reader that meets
/// another version leaves the fragments alone.
const FRAGMENT_RECORD_SCHEMA_VERSION: u32 = 1;

/// How long the fragments stay after the finalize run that joined them, as in mc. A finalize
/// that must run again, as after a held Stop cut, reads every fragment.
const FRAGMENT_KEEP_AFTER_FINALIZE: Duration = Duration::from_hours(1);

/// How long a pass that kept the fragments waits before the next try. A refusal is a fault that
/// rarely mends itself, and each try may hash the whole `call.mp4`.
const KEPT_RETRY_AFTER: Duration = Duration::from_hours(6);

/// The kept passes a folder gets: a day of tries at `KEPT_RETRY_AFTER`. A fault that outlasts
/// them gives up the release, and the fragments stay until the media purge.
const MAX_KEPT_TRIES: u32 = 4;

/// Where a call folder's video fragments are in their life.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum FragmentRelease {
    /// The fragments are on disk and no pass has decided on them. A folder with no record, or
    /// a record this build does not read, is here.
    Held,
    /// `tries` passes kept every fragment, the last for `reason`. A pass after
    /// `KEPT_RETRY_AFTER` tries again. A record written before the count existed reads as one
    /// try.
    Kept {
        reason: FragmentsKept,
        kept_at: Timestamp,
        #[serde(default = "one_try")]
        tries: u32,
    },
    /// `MAX_KEPT_TRIES` passes kept every fragment, the last for `reason` at `gave_up_at`. No
    /// release pass runs again; the media purge still deletes them.
    GaveUp {
        reason: FragmentsKept,
        gave_up_at: Timestamp,
    },
    /// A pass deleted the fragments `call.mp4` holds. The `unplaced_segments` stay: their
    /// folders hold frames `call.mp4` does not.
    Released {
        file_count: u64,
        bytes: u64,
        unplaced_segments: Vec<u32>,
        released_at: Timestamp,
    },
    /// The media purge deleted every `NNN-video` folder of the call, `unplaced_segments`
    /// included. Nothing is left to decide on.
    Purged {
        file_count: u64,
        bytes: u64,
        purged_at: Timestamp,
    },
}

const fn one_try() -> u32 {
    1
}

/// What a release pass or the media purge found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FragmentReleaseEvent {
    Kept {
        reason: FragmentsKept,
        at: Timestamp,
    },
    Released {
        file_count: u64,
        bytes: u64,
        unplaced_segments: Vec<u32>,
        at: Timestamp,
    },
    Purged {
        file_count: u64,
        bytes: u64,
        at: Timestamp,
    },
}

/// Why a pass kept every fragment of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FragmentsKept {
    /// The finalize record's last run did not write `call.mp4` from the manifests as they are
    /// now, or `call.mp4` is gone.
    NotFinalized,
    /// `call.mp4` is no regular file, or is empty.
    CallFileNotRegular,
    /// `call.mp4` differs in size from the finalize record, or in size or SHA-256 from the
    /// media manifest.
    CallFileChanged,
    /// The media manifest says `call.mp4` holds no video, yet the plan places video parts.
    NoVideoInCallFile,
    /// A placed video part ends after the length finalize recorded for `call.mp4`.
    CallFileShort,
    /// The media manifest lists fragments, as for a call imported from mc: the archive and the
    /// retention purge own them.
    FragmentsInManifest,
    /// A segment folder or a fragment is a symlink, no regular file, or outside its segment
    /// folder.
    UnsafePath,
    /// A file could not be deleted. Others may be gone; each is in `call.mp4`.
    DeleteFailed,
    /// A manifest or a file's metadata could not be read.
    LocalFault,
}

impl FragmentsKept {
    /// The reason's name, for the `media.fragments_kept` log field.
    const fn as_str(self) -> &'static str {
        match self {
            Self::NotFinalized => "not_finalized",
            Self::CallFileNotRegular => "call_file_not_regular",
            Self::CallFileChanged => "call_file_changed",
            Self::NoVideoInCallFile => "no_video_in_call_file",
            Self::CallFileShort => "call_file_short",
            Self::FragmentsInManifest => "fragments_in_manifest",
            Self::UnsafePath => "unsafe_path",
            Self::DeleteFailed => "delete_failed",
            Self::LocalFault => "local_fault",
        }
    }
}

impl FragmentRelease {
    /// The state's name, for the `lifecycle.to` log field.
    const fn as_str(&self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Kept { .. } => "kept",
            Self::GaveUp { .. } => "gave_up",
            Self::Released { .. } => "released",
            Self::Purged { .. } => "purged",
        }
    }
}

/// The state after `event`, or `None` when the state takes no such event. The table:
///
/// | From | Event | To |
/// |---|---|---|
/// | `Held` | `Kept` | `Kept { tries: 1 }` |
/// | `Kept { tries }`, `tries + 1 < MAX_KEPT_TRIES` | `Kept` | `Kept { tries + 1 }` |
/// | `Kept { tries }`, `tries + 1 >= MAX_KEPT_TRIES` | `Kept` | `GaveUp` |
/// | `Held`, `Kept` | `Released` | `Released` |
/// | `Held`, `Kept`, `GaveUp`, `Released` | `Purged` | `Purged` |
///
/// `GaveUp` and `Released` take nothing else, and `Purged` nothing at all: no file is left to
/// decide on.
fn step(current: &FragmentRelease, event: FragmentReleaseEvent) -> Option<FragmentRelease> {
    match (current, event) {
        (FragmentRelease::Held, FragmentReleaseEvent::Kept { reason, at }) => {
            Some(FragmentRelease::Kept {
                reason,
                kept_at: at,
                tries: 1,
            })
        }
        (FragmentRelease::Kept { tries, .. }, FragmentReleaseEvent::Kept { reason, at }) => {
            Some(kept_again(*tries, reason, at))
        }
        (
            FragmentRelease::Held | FragmentRelease::Kept { .. },
            FragmentReleaseEvent::Released {
                file_count,
                bytes,
                unplaced_segments,
                at,
            },
        ) => Some(FragmentRelease::Released {
            file_count,
            bytes,
            unplaced_segments,
            released_at: at,
        }),
        (
            FragmentRelease::Held
            | FragmentRelease::Kept { .. }
            | FragmentRelease::GaveUp { .. }
            | FragmentRelease::Released { .. },
            FragmentReleaseEvent::Purged {
                file_count,
                bytes,
                at,
            },
        ) => Some(FragmentRelease::Purged {
            file_count,
            bytes,
            purged_at: at,
        }),
        (
            FragmentRelease::GaveUp { .. } | FragmentRelease::Released { .. },
            FragmentReleaseEvent::Kept { .. } | FragmentReleaseEvent::Released { .. },
        )
        | (
            FragmentRelease::Purged { .. },
            FragmentReleaseEvent::Kept { .. }
            | FragmentReleaseEvent::Released { .. }
            | FragmentReleaseEvent::Purged { .. },
        ) => None,
    }
}

/// The state after one more kept pass on a folder `tries` passes kept.
const fn kept_again(tries: u32, reason: FragmentsKept, at: Timestamp) -> FragmentRelease {
    let tries = tries.saturating_add(1);
    if tries >= MAX_KEPT_TRIES {
        FragmentRelease::GaveUp {
            reason,
            gave_up_at: at,
        }
    } else {
        FragmentRelease::Kept {
            reason,
            kept_at: at,
            tries,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct FragmentRecord {
    schema_version: u32,
    release: FragmentRelease,
}

/// The folder's fragment state. A missing or unreadable record reads as `Held`, which deletes
/// nothing by itself: every check runs again.
pub(crate) fn fragment_release(folder: &Path) -> FragmentRelease {
    std::fs::read_to_string(folder.join(FRAGMENT_RECORD_FILE_NAME))
        .ok()
        .and_then(|text| serde_json::from_str::<FragmentRecord>(&text).ok())
        .filter(|record| record.schema_version == FRAGMENT_RECORD_SCHEMA_VERSION)
        .map_or(FragmentRelease::Held, |record| record.release)
}

/// Whether a release pass on `folder` would decide on its fragments at `now`: the folder has
/// a written finalize run an hour old, or a kept pass whose retry is due.
/// The host asks before it reads the manifest and takes the folder's locks.
#[must_use]
pub fn is_release_pass_due(folder: &Path, now: Timestamp) -> bool {
    is_pass_due(&fragment_release(folder), folder, now)
}

/// Runs one release pass on a finalized folder. The pass logs what it decided.
/// `manifest` is the media manifest the finalize run returned. The caller holds the folder's
/// `archive.lock` too, and runs the pass only for a folder whose call job is done.
///
/// A folder whose finalize run is less than `FRAGMENT_KEEP_AFTER_FINALIZE` old, or whose last
/// refusal is less than `KEPT_RETRY_AFTER` old, is left as it is.
///
/// # Errors
///
/// `Io` or `Record` when the fragment record cannot be written. The deletes it records stay
/// done, and the next pass reads a segment folder that is gone as released.
pub fn release_fragments(
    held: &HeldFolder,
    manifest: &MediaManifest,
    now: Timestamp,
) -> Result<(), FinalizeError> {
    let folder = held.folder();
    let current = fragment_release(folder);
    if !is_pass_due(&current, folder, now) {
        return Ok(());
    }
    let event = match check::releasable(folder, manifest) {
        Ok(releasable) => match delete::delete_fragments(&releasable) {
            Ok(freed) => FragmentReleaseEvent::Released {
                file_count: freed.file_count,
                bytes: freed.bytes,
                unplaced_segments: releasable.unplaced_segments,
                at: now,
            },
            Err(reason) => FragmentReleaseEvent::Kept { reason, at: now },
        },
        Err(reason) => FragmentReleaseEvent::Kept { reason, at: now },
    };
    let Some(next) = step(&current, event) else {
        return Ok(());
    };
    log_step(&next);
    save_release(folder, &next)
}

fn save_release(folder: &Path, release: &FragmentRelease) -> Result<(), FinalizeError> {
    write_json_atomically(
        folder,
        FRAGMENT_RECORD_FILE_NAME,
        &FragmentRecord {
            schema_version: FRAGMENT_RECORD_SCHEMA_VERSION,
            release: release.clone(),
        },
    )
}

/// Whether a pass may decide on the fragments now.
fn is_pass_due(current: &FragmentRelease, folder: &Path, now: Timestamp) -> bool {
    let is_after = |since: Timestamp, wait: Duration| {
        let wait = SignedDuration::try_from(wait).unwrap_or(SignedDuration::MAX);
        since.checked_add(wait).is_ok_and(|due_at| now >= due_at)
    };
    match current {
        FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. }
        | FragmentRelease::Purged { .. } => false,
        FragmentRelease::Kept { kept_at, .. } => is_after(*kept_at, KEPT_RETRY_AFTER),
        // A folder with no written run gets no record: the job that finalizes it is not done.
        FragmentRelease::Held => crate::record::written_run(folder)
            .is_some_and(|run| is_after(run.recorded_at, FRAGMENT_KEEP_AFTER_FINALIZE)),
    }
}

fn log_step(next: &FragmentRelease) {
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
            file_count, bytes, ..
        } => log_purged(next, *file_count, *bytes),
        FragmentRelease::Held => {}
    }
}

// Each tracing field adds branches to the expansion, so one log line per function keeps
// `log_step` under the cognitive complexity limit.
fn log_kept(next: &FragmentRelease, reason: FragmentsKept) {
    tracing::warn!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        media.fragments_kept = reason.as_str(),
        "kept a finalized call's video fragments"
    );
}

fn log_gave_up(next: &FragmentRelease, reason: FragmentsKept) {
    tracing::warn!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        media.fragments_kept = reason.as_str(),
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

fn log_purged(next: &FragmentRelease, file_count: u64, bytes: u64) {
    tracing::info!(
        lifecycle.name = "video_fragments",
        lifecycle.to = next.as_str(),
        video.fragment_count = file_count,
        media.fragment_bytes_freed = bytes,
        "the media purge deleted a call's video fragments"
    );
}
