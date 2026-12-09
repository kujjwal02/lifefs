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
//! then stay until the media purge. [`release_fragments`] returns each pass's
//! [`FragmentsReport`], which the desktop sends to the server, so a kept or given-up release
//! shows on the meeting page and in Settings (decision 128).
//!
//! [`purge_fragments`] is the media purge's delete of the fragments: the purge deletes the
//! call's video, and a fragment is video. With the video purge switch off it keeps each segment
//! folder `call.mp4` does not fully hold, since no verified Drive copy holds those frames
//! (decision 126).

mod check;
mod delete;
mod kept;
mod purge;
mod purged_call;
mod release_log;
mod segment_placement;

pub use kept::FragmentsKept;
pub use purge::{FragmentPurgeError, UnplacedVideo, purge_fragments};
pub use purged_call::{
    CallFilePlacement, HeldFragments, PurgedCallRefusal, held_fragments, is_purged_already,
    purge_purged_call_fragments,
};
use release_log::log_step;

use std::path::Path;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{FragmentsReport, MediaManifest};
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
    /// The media purge deleted the call's `NNN-video` folders. With the video purge switch off
    /// it kept each folder `call.mp4` does not fully hold, listed in `kept_unplaced_segments`
    /// (decision 126); a later purge of the call, after a restore, deletes them when the switch
    /// is on. A record written before the field existed kept none. The counts and `purged_at`
    /// are the last purge's: a later purge overwrites them.
    Purged {
        file_count: u64,
        bytes: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kept_unplaced_segments: Vec<u32>,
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
        kept_unplaced_segments: Vec<u32>,
        at: Timestamp,
    },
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
/// | `Purged` that kept unplaced segments | `Purged` | `Purged` |
///
/// `GaveUp` and `Released` take nothing else. `Purged` takes nothing else, and a `Purged` that
/// kept no folder takes nothing at all: no file is left to decide on. [`is_purge_due`] says when
/// a purge runs to give the `Purged` event.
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
            | FragmentRelease::Released { .. }
            | FragmentRelease::Purged { .. },
            FragmentReleaseEvent::Purged {
                file_count,
                bytes,
                kept_unplaced_segments,
                at,
            },
        ) => after_purge(
            current,
            FragmentRelease::Purged {
                file_count,
                bytes,
                kept_unplaced_segments,
                purged_at: at,
            },
        ),
        (
            FragmentRelease::GaveUp { .. }
            | FragmentRelease::Released { .. }
            | FragmentRelease::Purged { .. },
            FragmentReleaseEvent::Kept { .. } | FragmentReleaseEvent::Released { .. },
        ) => None,
    }
}

/// Whether a media purge with `unplaced` has folders to decide on, before it reads any:
///
/// | State | `unplaced` | Due |
/// |---|---|---|
/// | `Held`, `Kept`, `GaveUp`, `Released` | either | yes |
/// | `Purged` that kept no folder | either | no |
/// | `Purged` that kept unplaced segments | `Keep` | no: they must stay |
/// | `Purged` that kept unplaced segments | `Delete` | yes |
const fn is_purge_due(current: &FragmentRelease, unplaced: UnplacedVideo) -> bool {
    match current {
        FragmentRelease::Held
        | FragmentRelease::Kept { .. }
        | FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. } => true,
        FragmentRelease::Purged {
            kept_unplaced_segments,
            ..
        } => match unplaced {
            UnplacedVideo::Keep => false,
            UnplacedVideo::Delete => !kept_unplaced_segments.is_empty(),
        },
    }
}

/// A media purge moves every state to `Purged`; a `Purged` moves again only when it kept folders.
fn after_purge(current: &FragmentRelease, purged: FragmentRelease) -> Option<FragmentRelease> {
    match current {
        FragmentRelease::Held
        | FragmentRelease::Kept { .. }
        | FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. } => Some(purged),
        FragmentRelease::Purged {
            kept_unplaced_segments,
            ..
        } => (!kept_unplaced_segments.is_empty()).then_some(purged),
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

/// Runs one release pass on a finalized folder. The pass logs what it decided and returns it,
/// or `None` when no pass was due.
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
) -> Result<Option<FragmentsReport>, FinalizeError> {
    let folder = held.folder();
    let current = fragment_release(folder);
    if !is_pass_due(&current, folder, now) {
        return Ok(None);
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
        return Ok(None);
    };
    log_step(&next);
    save_release(folder, &next)?;
    Ok(report_of(&next))
}

/// The report the server keeps of a pass that moved the release to `next`.
const fn report_of(next: &FragmentRelease) -> Option<FragmentsReport> {
    match next {
        FragmentRelease::Kept { reason, .. } => Some(FragmentsReport::Kept { reason: *reason }),
        FragmentRelease::GaveUp { reason, .. } => Some(FragmentsReport::GaveUp { reason: *reason }),
        FragmentRelease::Released { .. } => Some(FragmentsReport::Released),
        // A pass never steps to these: only the media purge purges.
        FragmentRelease::Held | FragmentRelease::Purged { .. } => None,
    }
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
