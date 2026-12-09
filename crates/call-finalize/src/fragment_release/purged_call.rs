//! The fragments of a call whose video already left the Mac (decision 119): a purge from before
//! the purge deleted fragments, or meeting-capture's archive, left every `NNN-video` folder.
//! `call.mp4` is gone, so the release checks cannot say which segments it held; the caller
//! proves a verified Drive copy of `call.mp4` instead, and every segment folder goes.
//!
//! A folder whose media purge already ran the fragment delete is no such folder: that purge
//! kept the segment folders `call.mp4` did not fully hold on purpose (decision 126), and they
//! stay.
//!
//! The delete is a one-time pass in two runs. [`held_fragments`] measures what a folder holds,
//! for a dry run the owner reads. [`purge_purged_call_fragments`] deletes only when the folder
//! still holds exactly that, and records `Purged`, so no release pass visits it again.

use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::delete::Freed;
use super::purge::segment_folders;
use super::purge::{FragmentPurgeError, io_error, refuse_unsafe_entry, remove_segment_folder};
use super::release_log::log_step;
use super::{FragmentRelease, FragmentReleaseEvent, fragment_release, save_release, step};

/// The `NNN-video` folders directly in a call folder, by segment number, with the regular
/// files they hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldFragments {
    pub segments: Vec<u32>,
    pub file_count: u64,
    pub bytes: u64,
}

/// Why a planned delete did not run.
#[derive(Debug, thiserror::Error)]
pub enum PurgedCallRefusal {
    /// The folder holds other segment folders or files than the dry run measured. Nothing was
    /// deleted.
    #[error("the call folder's video fragments changed since the dry run")]
    ChangedSincePlan { now: HeldFragments },
    /// A media purge with the fragment delete took the folder; what it kept stays.
    #[error("a media purge already decided on the call folder's video fragments")]
    PurgedAlready,
    #[error(transparent)]
    Purge(#[from] FragmentPurgeError),
}

impl PurgedCallRefusal {
    /// The `error.kind` log value.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ChangedSincePlan { .. } => "fragments.changed_since_plan",
            Self::PurgedAlready => "fragments.purged_already",
            Self::Purge(error) => error.kind(),
        }
    }
}

/// Whether a media purge already ran the fragment delete in `folder`. The fragments it left
/// are kept on purpose, so the one-time pass leaves them.
#[must_use]
pub fn is_purged_already(folder: &Path) -> bool {
    match fragment_release(folder) {
        FragmentRelease::Purged { .. } => true,
        FragmentRelease::Held
        | FragmentRelease::Kept { .. }
        | FragmentRelease::GaveUp { .. }
        | FragmentRelease::Released { .. } => false,
    }
}

/// Measures the segment folders of `folder`. A segment folder that holds a symlink or a folder
/// is refused, as the purge refuses it.
///
/// # Errors
///
/// `UnsafePath` for such an entry, `Io` when a folder or file cannot be read.
pub fn held_fragments(folder: &Path) -> Result<HeldFragments, FragmentPurgeError> {
    let mut held = HeldFragments {
        segments: Vec::new(),
        file_count: 0,
        bytes: 0,
    };
    let mut segment_folders = segment_folders(folder)?;
    segment_folders.sort_unstable_by_key(|(segment, _)| *segment);
    for (segment, segment_folder) in segment_folders {
        refuse_unsafe_entry(&segment_folder)?;
        for entry in std::fs::read_dir(&segment_folder).map_err(io_error(&segment_folder))? {
            let entry = entry.map_err(io_error(&segment_folder))?;
            let path = entry.path();
            held.file_count += 1;
            held.bytes += entry.metadata().map_err(io_error(&path))?.len();
        }
        held.segments.push(segment);
    }
    Ok(held)
}

/// Deletes every segment folder of `folder` when it still holds exactly `planned`, and records
/// `Purged`. The caller has proved that Drive holds a verified copy of the call's video, that
/// `call.mp4` is gone from the folder, and holds the folder and its `archive.lock`. Returns what
/// went.
///
/// # Errors
///
/// `PurgedAlready` when a media purge took the folder, `ChangedSincePlan` when the folder holds
/// anything else now; the `FragmentPurgeError` of a
/// delete or of the record.
pub fn purge_purged_call_fragments(
    folder: &Path,
    planned: &HeldFragments,
    now: Timestamp,
) -> Result<HeldFragments, PurgedCallRefusal> {
    let current = fragment_release(folder);
    if let FragmentRelease::Purged { .. } = current {
        return Err(PurgedCallRefusal::PurgedAlready);
    }
    let held = held_fragments(folder)?;
    if held != *planned {
        return Err(PurgedCallRefusal::ChangedSincePlan { now: held });
    }
    let mut freed = Freed::default();
    let mut first_error = None;
    for (_segment, segment_folder) in segment_folders(folder)? {
        if let Err(error) = remove_segment_folder(&segment_folder, &mut freed) {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error.into());
    }
    let event = FragmentReleaseEvent::Purged {
        file_count: freed.file_count,
        bytes: freed.bytes,
        kept_unplaced_segments: Vec::new(),
        at: now,
    };
    if let Some(next) = step(&current, event) {
        log_step(&next);
        save_release(folder, &next).map_err(FragmentPurgeError::Record)?;
    }
    Ok(HeldFragments {
        segments: held.segments,
        file_count: freed.file_count,
        bytes: freed.bytes,
    })
}
